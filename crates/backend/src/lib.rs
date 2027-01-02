mod entry;
mod library;
#[cfg(test)] mod library_tests;
mod program;
mod runtime;
mod stream_layout;
mod streams;

use runtime::{RuntimeIds, language_signature, status_signature};

use cranelift_codegen::ir::{
    AbiParam, InstBuilder, MemFlagsData, Signature, StackSlot, StackSlotData, StackSlotKind,
    TrapCode, Value, condcodes::IntCC, types,
};
use cranelift_codegen::settings::Configurable;
use cranelift_codegen::{isa, settings};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Switch, Variable};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule, object};
use std::collections::{HashMap, hash_map::Entry};
use std::error::Error;
use stream_layout::StreamLayout;
use streams::{StreamFrame, define_stream_factory, stream_entry};
use xb_middle::{
    CallTarget, CheckedArithmetic, Comparison, EXCEPTION_SIGNAL, EXIT_SIGNAL, FailureCode,
    Instruction, IntegerBinary, MirFunction, MirProgram, Operation, STREAM_YIELDED, Slot,
    SourceFile, Span, Terminator, ValueId,
};

type BackendResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const EXIT_OK: i64 = 0;
const WINDOWS_X64_TARGET: &str = "x86_64-pc-windows-msvc";

/// Emits a relocatable object for the compiler's operating system and architecture.
pub fn emit_object(program: &MirProgram) -> BackendResult<Vec<u8>> {
    emit_with_entry(program, "main")
}

/// Emits an object whose entry point is called by the bundled Rust startup code.
pub fn emit_standalone_object(program: &MirProgram) -> BackendResult<Vec<u8>> {
    emit_with_entry(program, "xb_native_main")
}

fn emit_with_entry(program: &MirProgram, entry_symbol: &str) -> BackendResult<Vec<u8>> {
    let (target, macos_minimum) = match (
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(target_env = "msvc"),
    ) {
        ("linux", "x86_64", _) => ("x86_64-unknown-linux-gnu", None),
        ("linux", "aarch64", _) => ("aarch64-unknown-linux-gnu", None),
        // These are the minimum deployment targets of the Rust runtime targets.
        ("macos", "x86_64", _) => ("x86_64-apple-darwin", Some((10, 12))),
        ("macos", "aarch64", _) => ("aarch64-apple-darwin", Some((11, 0))),
        ("windows", "x86_64", true) => (WINDOWS_X64_TARGET, None),
        (os, arch, _) => return Err(format!("未対応のプラットフォームです: {os}/{arch}").into()),
    };
    emit_for_target(program, entry_symbol, target, macos_minimum)
}

fn emit_for_target(
    program: &MirProgram,
    entry_symbol: &str,
    target: &str,
    macos_minimum: Option<(u32, u32)>,
) -> BackendResult<Vec<u8>> {
    let mut flags = settings::builder();
    flags.set("is_pic", "true")?;
    flags.set("opt_level", "speed")?;
    if target == WINDOWS_X64_TARGET {
        // Touch each guard page when a frame spans multiple Windows stack pages.
        flags.set("enable_probestack", "true")?;
        flags.set("probestack_strategy", "inline")?;
    }
    let triple = target
        .parse()
        .map_err(|error| format!("ターゲット {target} を解釈できません: {error}"))?;
    let isa = isa::lookup(triple)?.finish(settings::Flags::new(flags))?;
    // ELF linkers discard unused text sections. Mach-O already uses symbol
    // subsections; non-COMDAT COFF sections are retained, and COFF has a limited
    // section count. Leave the latter formats on their existing layout.
    let split_sections = isa.triple().binary_format.into_str() == "elf";
    let mut object_builder = ObjectBuilder::new(isa, "xbn", default_libcall_names())?;
    object_builder.per_function_section(split_sections);
    object_builder.per_data_object_section(split_sections);
    let mut module = ObjectModule::new(object_builder);
    let mut builder_context = FunctionBuilderContext::new();

    let runtime_ids = RuntimeIds::declare(&mut module, program)?;
    let symbols = program::ProgramSymbols::declare(&mut module, program)?;
    symbols.define(&mut module, &mut builder_context, program, &runtime_ids)?;
    if let Some(name) = &program.libraries.signature {
        library::define_signature(&mut module, &mut builder_context, name)?;
    }
    if program.libraries.cleanup.is_none() {
        entry::define(
            &mut module,
            &mut builder_context,
            entry_symbol,
            symbols.functions[program.entry.0],
            &runtime_ids,
            symbols.lifecycle.as_ref(),
        )?;
    }

    let mut product = module.finish();
    if let Some((major, minor)) = macos_minimum {
        let mut version = object::write::MachOBuildVersion::default();
        version.platform = object::macho::PLATFORM_MACOS;
        version.minos = (major << 16) | (minor << 8);
        product.object.set_macho_build_version(version);
    }
    Ok(product.emit()?)
}

const GLOBAL_INITIALIZED: i32 = 8;

struct Storage<'a> {
    variables: Vec<Variable>,
    values: Vec<Option<Value>>,
    cleanup_slots: Option<(StackSlot, Vec<Option<i32>>)>,
    frame: Option<StreamFrame<'a>>,
}

impl Storage<'_> {
    fn read_slot(&self, builder: &mut FunctionBuilder, slot: Slot) -> Value {
        if let Some(frame) = self.frame
            && let Some(index) = frame.layout.slots[slot.0]
        {
            builder.ins().load(
                types::I64,
                MemFlagsData::new(),
                frame.words,
                ((index + 1) * 8) as i32,
            )
        } else if let Some((stack, offset)) = self.cleanup_slot(slot) {
            builder.ins().stack_load(types::I64, types::I64, stack, offset)
        } else {
            builder.use_var(self.variables[slot.0])
        }
    }

    fn write_slot(&self, builder: &mut FunctionBuilder, slot: Slot, value: Value) {
        if let Some(frame) = self.frame
            && let Some(index) = frame.layout.slots[slot.0]
        {
            builder.ins().store(
                MemFlagsData::new(),
                value,
                frame.words,
                ((index + 1) * 8) as i32,
            );
        } else if let Some((stack, offset)) = self.cleanup_slot(slot) {
            builder.ins().stack_store(types::I64, value, stack, offset);
        } else {
            builder.def_var(self.variables[slot.0], value);
        }
    }

    fn cleanup_slot(&self, slot: Slot) -> Option<(StackSlot, i32)> {
        let (stack, offsets) = self.cleanup_slots.as_ref()?;
        Some((*stack, offsets[slot.0]?))
    }

    fn read_value(&self, builder: &mut FunctionBuilder, id: ValueId) -> Value {
        let value = self.values[id.0].expect("MIR value must be defined before use");
        if let Some(frame) = self.frame
            && let Some(index) = frame.layout.values[id.0]
        {
            let ty = builder.func.dfg.value_type(value);
            builder.ins().load(
                ty,
                MemFlagsData::new(),
                frame.words,
                ((index + 1) * 8) as i32,
            )
        } else {
            value
        }
    }

    fn write_value(&mut self, builder: &mut FunctionBuilder, id: ValueId, value: Value) {
        if let Some(frame) = self.frame
            && let Some(index) = frame.layout.values[id.0]
        {
            builder.ins().store(
                MemFlagsData::new(),
                value,
                frame.words,
                ((index + 1) * 8) as i32,
            );
        }
        self.values[id.0] = Some(value);
    }
}

// Runtime calls borrow argv and the out parameter only until they return.
// Cranelift lays out the frame after lowering, so grow argv to its largest use.
fn call_slot(
    builder: &mut FunctionBuilder<'_>,
    slot: &mut Option<StackSlot>,
    bytes: u32,
) -> StackSlot {
    if let Some(id) = *slot {
        let data = &mut builder.func.sized_stack_slots[id];
        data.size = data.size.max(bytes);
        return id;
    }
    let id =
        builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, bytes, 3));
    *slot = Some(id);
    id
}

fn load_gc_work(
    builder: &mut FunctionBuilder,
    pointer: cranelift_codegen::ir::Type,
    has_work: (
        Option<cranelift_codegen::ir::GlobalValue>,
        Option<cranelift_codegen::ir::FuncRef>,
    ),
) -> Value {
    if let Some(local) = has_work.1 {
        let call = builder.ins().call(local, &[]);
        return builder.inst_results(call)[0];
    }
    let address = builder
        .ins()
        .symbol_value(pointer, has_work.0.expect("legacy global GC flag"));
    builder
        .ins()
        .atomic_load(pointer, MemFlagsData::trusted(), address)
}

fn define_body<'a>(
    module: &mut ObjectModule,
    func: &mut cranelift_codegen::ir::Function,
    builder_context: &mut FunctionBuilderContext,
    program: &'a MirFunction,
    layout: Option<&StreamLayout>,
    functions: &[FuncId],
    globals: &[DataId],
    literals: &mut HashMap<&'a [u8], DataId>,
    print_ref: cranelift_codegen::ir::FuncRef,
    runtime_ids: &RuntimeIds,
    busy_fallback: Option<FuncId>,
    mut locations: Option<&mut Locations<'_>>,
) -> BackendResult<()> {
    let retain = module.declare_func_in_func(runtime_ids.retain, func);
    let release = module.declare_func_in_func(runtime_ids.release, func);
    let gc = runtime_ids.gc.as_ref().map(|gc| {
        (
            (
                gc.has_work.map(|id| module.declare_data_in_func(id, func)),
                gc.local_pending.map(|id| module.declare_func_in_func(id, func)),
            ),
            module.declare_func_in_func(gc.safe_point, func),
        )
    });
    let busy_fallback = busy_fallback.map(|id| module.declare_func_in_func(id, func));
    let record_failure = module.declare_func_in_func(runtime_ids.record_failure, func);
    let raise = module.declare_func_in_func(runtime_ids.raise, func);
    let pending_kind = module.declare_func_in_func(runtime_ids.pending_kind, func);
    let take_pending = module.declare_func_in_func(runtime_ids.take_pending, func);
    let restore_pending = module.declare_func_in_func(runtime_ids.restore_pending, func);
    let target_config = module.target_config();
    let mut builder = FunctionBuilder::new(func, builder_context);
    let blocks: Vec<_> = program
        .blocks
        .iter()
        .map(|_| builder.create_block())
        .collect();
    // Per activation, not per program: recursive calls get their own frame.
    // The two regions may both be live during a call and must stay disjoint.
    let mut runtime_args = None;
    let mut runtime_result = None;
    let order = program.reverse_postorder();
    // Each failure edge shares the same initialized storage. Using SSA
    // variables here would put one block argument per live managed slot on
    // every incoming edge, recreating the quadratic cleanup.
    let cleanup_slots = if program.share_signal_cleanup && !program.managed_slots.is_empty() {
        debug_assert!(layout.is_none());
        let mut offsets = vec![None; program.slot_count];
        let size = u32::try_from(program.managed_slots.len() * 8)?;
        let stack = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            3,
        ));
        for (index, slot) in program.managed_slots.iter().enumerate() {
            offsets[slot.0] = Some(i32::try_from(index * 8)?);
        }
        Some((stack, offsets))
    } else {
        None
    };
    let mut storage = Storage {
        variables: (0..program.slot_count)
            .map(|_| builder.declare_var(types::I64))
            .collect(),
        values: vec![None; program.value_count],
        cleanup_slots,
        frame: None,
    };
    let transfer = if let Some(layout) = layout {
        let (frame, transfer) = stream_entry(&mut builder, program, &blocks, &order, layout);
        storage.frame = Some(frame);
        transfer
    } else {
        builder.append_block_params_for_function_params(blocks[0]);
        builder.switch_to_block(blocks[0]);
        let params = builder.block_params(blocks[0]).to_vec();
        if let Some(busy) = busy_fallback {
            let (has_work, _) = gc.expect("versioned loop must have GC hooks");
            let pending = load_gc_work(&mut builder, target_config.pointer_type(), has_work);
            let call_busy = builder.create_block();
            let idle = builder.create_block();
            builder.set_cold_block(call_busy);
            builder.ins().brif(pending, call_busy, &[], idle, &[]);
            builder.switch_to_block(call_busy);
            let call = builder.ins().call(busy, &params);
            let results = builder.inst_results(call).to_vec();
            builder.ins().return_(&results);
            builder.switch_to_block(idle);
        }
        let mut params = params.into_iter();
        let transfer = params
            .next()
            .expect("language function has a transfer pointer");
        for (index, param) in params.enumerate() {
            storage.write_slot(&mut builder, Slot(index), param);
        }
        for &slot in &program.managed_slots {
            if slot.0 < program.parameter_count {
                let value = storage.read_slot(&mut builder, slot);
                builder.ins().call(retain, &[value]);
            } else {
                let zero = builder.ins().iconst(types::I64, 0);
                storage.write_slot(&mut builder, slot, zero);
            }
        }
        transfer
    };

    for id in order {
        let block = &program.blocks[id.0];
        if id.0 != 0 || storage.frame.is_some() {
            builder.switch_to_block(blocks[id.0]);
        }
        for instruction in &block.instructions {
            let (dst, value) = match *instruction {
                Instruction::Safepoint => {
                    if let Some((has_work, safe_point)) = gc.filter(|_| busy_fallback.is_none()) {
                        // The flag is mutable (retain/release and GC calls may
                        // change it). An empty queue skips the call and does
                        // not touch thread-local collector state.
                        let pointer = target_config.pointer_type();
                        let pending = load_gc_work(&mut builder, pointer, has_work);
                        let poll = builder.create_block();
                        let resume = builder.create_block();
                        builder.set_cold_block(poll);
                        builder.ins().brif(pending, poll, &[], resume, &[]);
                        builder.switch_to_block(poll);
                        builder.ins().call(safe_point, &[]);
                        builder.ins().jump(resume, &[]);
                        builder.switch_to_block(resume);
                    }
                    continue;
                }
                Instruction::RecordFailure { code, span, caller } => {
                    let status = match code {
                        FailureCode::Immediate(code) => {
                            builder.ins().iconst(types::I32, code as i64)
                        }
                        FailureCode::Status(value) => storage.read_value(&mut builder, value),
                    };
                    let (address, length) =
                        emit_location(module, &mut builder, locations.as_deref_mut(), span)?;
                    let caller = builder.ins().iconst(types::I32, i64::from(caller));
                    builder
                        .ins()
                        .call(record_failure, &[status, address, length, caller, transfer]);
                    continue;
                }
                Instruction::Raise { value, span } => {
                    let (address, length) =
                        emit_location(module, &mut builder, locations.as_deref_mut(), span)?;
                    let value = storage.read_value(&mut builder, value);
                    builder
                        .ins()
                        .call(raise, &[value, address, length, transfer]);
                    continue;
                }
                Instruction::PendingKind { dst } => {
                    let call = builder.ins().call(pending_kind, &[transfer]);
                    (dst, builder.inst_results(call)[0])
                }
                Instruction::TakePending { dst } => {
                    let call = builder.ins().call(take_pending, &[transfer]);
                    (dst, builder.inst_results(call)[0])
                }
                Instruction::RestorePending { value } => {
                    let value = storage.read_value(&mut builder, value);
                    builder.ins().call(restore_pending, &[value, transfer]);
                    continue;
                }
                Instruction::LiteralAddress { dst, ref bytes } => {
                    let id = match literals.entry(bytes) {
                        Entry::Occupied(entry) => *entry.get(),
                        Entry::Vacant(entry) => {
                            let id = module.declare_anonymous_data(false, false)?;
                            let mut data = DataDescription::new();
                            // Even an empty slice requires a valid address.
                            let payload: &[u8] = if bytes.is_empty() { &[0] } else { bytes };
                            data.define(payload.into());
                            module.define_data(id, &data)?;
                            *entry.insert(id)
                        }
                    };
                    let symbol = module.declare_data_in_func(id, builder.func);
                    (dst, builder.ins().symbol_value(types::I64, symbol))
                }
                Instruction::ConstInt { dst, value } => {
                    (dst, builder.ins().iconst(types::I64, value))
                }
                Instruction::Load { dst, slot } => (dst, storage.read_slot(&mut builder, slot)),
                Instruction::Store { slot, value } => {
                    let value = storage.read_value(&mut builder, value);
                    storage.write_slot(&mut builder, slot, value);
                    continue;
                }
                Instruction::Compare { dst, op, lhs, rhs } => {
                    let lhs = storage.read_value(&mut builder, lhs);
                    let rhs = storage.read_value(&mut builder, rhs);
                    let result = builder.ins().icmp(int_condition(op), lhs, rhs);
                    (dst, builder.ins().uextend(types::I64, result))
                }
                Instruction::IntegerBinary { dst, op, lhs, rhs } => {
                    let lhs = storage.read_value(&mut builder, lhs);
                    let rhs = storage.read_value(&mut builder, rhs);
                    let ins = builder.ins();
                    let result = match op {
                        IntegerBinary::Add => ins.iadd(lhs, rhs),
                        IntegerBinary::Subtract => ins.isub(lhs, rhs),
                        IntegerBinary::Multiply => ins.imul(lhs, rhs),
                        IntegerBinary::Divide => ins.sdiv(lhs, rhs),
                        IntegerBinary::Remainder => ins.srem(lhs, rhs),
                        IntegerBinary::BitAnd => ins.band(lhs, rhs),
                        IntegerBinary::BitOr => ins.bor(lhs, rhs),
                        IntegerBinary::BitXor => ins.bxor(lhs, rhs),
                        IntegerBinary::ShiftLeft => ins.ishl(lhs, rhs),
                        IntegerBinary::ShiftRight => ins.sshr(lhs, rhs),
                    };
                    (dst, result)
                }
                Instruction::BitNot { dst, operand } => {
                    let operand = storage.read_value(&mut builder, operand);
                    (dst, builder.ins().bnot(operand))
                }
                Instruction::Select {
                    dst,
                    condition,
                    when_true,
                    when_false,
                } => {
                    let condition = storage.read_value(&mut builder, condition);
                    let when_true = storage.read_value(&mut builder, when_true);
                    let when_false = storage.read_value(&mut builder, when_false);
                    (dst, builder.ins().select(condition, when_true, when_false))
                }
                Instruction::FunctionAddress { dst, function } => {
                    let reference =
                        module.declare_func_in_func(functions[function.0], builder.func);
                    (dst, builder.ins().func_addr(types::I64, reference))
                }
                Instruction::LoadGlobal { dst, global } => {
                    let symbol = module.declare_data_in_func(globals[global.0], builder.func);
                    let address = builder.ins().symbol_value(types::I64, symbol);
                    (
                        dst,
                        builder
                            .ins()
                            .load(types::I64, MemFlagsData::new(), address, 0),
                    )
                }
                Instruction::StoreGlobal {
                    global,
                    value,
                    initialize,
                } => {
                    let symbol = module.declare_data_in_func(globals[global.0], builder.func);
                    let address = builder.ins().symbol_value(types::I64, symbol);
                    let value = storage.read_value(&mut builder, value);
                    builder.ins().store(MemFlagsData::new(), value, address, 0);
                    if initialize {
                        let initialized = builder.ins().iconst(types::I8, 1);
                        builder.ins().store(
                            MemFlagsData::new(),
                            initialized,
                            address,
                            GLOBAL_INITIALIZED,
                        );
                    }
                    continue;
                }
                Instruction::Retain { value } => {
                    let value = storage.read_value(&mut builder, value);
                    builder.ins().call(retain, &[value]);
                    continue;
                }
                Instruction::ClearSlot { slot } => {
                    let value = storage.read_slot(&mut builder, slot);
                    builder.ins().call(release, &[value]);
                    let zero = builder.ins().iconst(types::I64, 0);
                    storage.write_slot(&mut builder, slot, zero);
                    continue;
                }
                Instruction::ReleaseGlobal { global } => {
                    let symbol = module.declare_data_in_func(globals[global.0], builder.func);
                    let address = builder.ins().symbol_value(types::I64, symbol);
                    let value = builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), address, 0);
                    builder.ins().call(release, &[value]);
                    let zero = builder.ins().iconst(types::I64, 0);
                    builder.ins().store(MemFlagsData::new(), zero, address, 0);
                    continue;
                }
                Instruction::PrintInt { value } => {
                    let value = storage.read_value(&mut builder, value);
                    builder.ins().call(print_ref, &[value]);
                    continue;
                }
            };
            storage.write_value(&mut builder, dst, value);
        }

        match *block
            .terminator
            .as_ref()
            .expect("MIR block must be terminated")
        {
            Terminator::Jump(next) => {
                builder.ins().jump(blocks[next.0], &[]);
            }
            Terminator::Branch {
                condition,
                when_true,
                when_false,
            } => {
                let condition = storage.read_value(&mut builder, condition);
                builder.ins().brif(
                    condition,
                    blocks[when_true.0],
                    &[],
                    blocks[when_false.0],
                    &[],
                );
            }
            Terminator::Switch {
                value,
                ref entries,
                fallback,
            } => {
                let value = storage.read_value(&mut builder, value);
                let (&(key, first), rest) = entries.split_first().expect("nonempty switch");
                // Keep a single cheap comparison for a frequently first-matched case.
                let dispatch = builder.create_block();
                let matched = builder.ins().icmp_imm_s(IntCC::Equal, value, key);
                builder
                    .ins()
                    .brif(matched, blocks[first.0], &[], dispatch, &[]);
                builder.switch_to_block(dispatch);
                let mut select = Switch::new();
                for &(key, target) in rest {
                    // The selector is an I64 bit pattern, including for negative values.
                    select.set_entry(u128::from(key as u64), blocks[target.0]);
                }
                // A contiguous run becomes an indirect jump in Cranelift.
                // For mixed keys on x64 that costs more than ordered branches.
                // Leave purely sparse switches on Cranelift's comparison tree.
                if module.isa().name() == "x64"
                    && select
                        .entries()
                        .keys()
                        .any(|key| select.entries().contains_key(&(key + 1)))
                {
                    for &(key, target) in rest {
                        let next = builder.create_block();
                        let matched = builder.ins().icmp_imm_s(IntCC::Equal, value, key);
                        builder
                            .ins()
                            .brif(matched, blocks[target.0], &[], next, &[]);
                        builder.switch_to_block(next);
                    }
                    builder.ins().jump(blocks[fallback.0], &[]);
                } else {
                    select.emit(&mut builder, value, blocks[fallback.0]);
                }
            }
            Terminator::CheckedBinary {
                dst,
                op,
                lhs,
                rhs,
                next,
                overflow,
            } => {
                let lhs = storage.read_value(&mut builder, lhs);
                let rhs = storage.read_value(&mut builder, rhs);
                let (result, failed) = match op {
                    CheckedArithmetic::Add => builder.ins().sadd_overflow(lhs, rhs),
                    CheckedArithmetic::Subtract => builder.ins().ssub_overflow(lhs, rhs),
                    CheckedArithmetic::Multiply => builder.ins().smul_overflow(lhs, rhs),
                };
                storage.write_value(&mut builder, dst, result);
                builder
                    .ins()
                    .brif(failed, blocks[overflow.0], &[], blocks[next.0], &[]);
            }
            Terminator::CheckedNegate {
                dst,
                operand,
                next,
                overflow,
            } => {
                let operand = storage.read_value(&mut builder, operand);
                let failed = builder.ins().icmp_imm_s(IntCC::Equal, operand, i64::MIN);
                let result = builder.ins().ineg(operand);
                storage.write_value(&mut builder, dst, result);
                builder
                    .ins()
                    .brif(failed, blocks[overflow.0], &[], blocks[next.0], &[]);
            }
            Terminator::CheckGlobal {
                global,
                next,
                failure,
            } => {
                let symbol = module.declare_data_in_func(globals[global.0], builder.func);
                let address = builder.ins().symbol_value(types::I64, symbol);
                let initialized =
                    builder
                        .ins()
                        .load(types::I8, MemFlagsData::new(), address, GLOBAL_INITIALIZED);
                builder
                    .ins()
                    .brif(initialized, blocks[next.0], &[], blocks[failure.0], &[]);
            }
            Terminator::Call {
                target,
                ref args,
                result,
                status,
                next,
                failure,
                returns_value,
            } => {
                let mut arguments = Vec::with_capacity(args.len() + 1);
                arguments.push(transfer);
                arguments.extend(args.iter().map(|&id| storage.read_value(&mut builder, id)));
                let (call, result_slot) = match target {
                    CallTarget::Runtime(
                        op @ (Operation::Len
                        | Operation::BytesGet
                        | Operation::BytesSet
                        | Operation::ArrayGet
                        | Operation::ArrayCheckIndex
                        | Operation::ArraySet
                        | Operation::ArrayUpdate),
                    ) => {
                        let runtime = module.declare_function(
                            op.runtime_symbol(),
                            Linkage::Import,
                            &status_signature(module, args.len() + usize::from(returns_value)),
                        )?;
                        let runtime = module.declare_func_in_func(runtime, builder.func);
                        let result_slot = returns_value.then(|| {
                            let slot = call_slot(&mut builder, &mut runtime_result, 8);
                            arguments.push(builder.ins().stack_addr(types::I64, slot, 0));
                            slot
                        });
                        let call = builder.ins().call(runtime, &arguments[1..]);
                        (call, result_slot)
                    }
                    CallTarget::Runtime(op) => {
                        let runtime = module.declare_function(
                            op.runtime_symbol(),
                            Linkage::Import,
                            &status_signature(module, 5),
                        )?;
                        let runtime = module.declare_func_in_func(runtime, builder.func);
                        let result_slot = call_slot(&mut builder, &mut runtime_result, 8);
                        let result_address = builder.ins().stack_addr(types::I64, result_slot, 0);
                        let slot = call_slot(
                            &mut builder,
                            &mut runtime_args,
                            (args.len().max(1) * 8) as u32,
                        );
                        for (i, &arg) in arguments[1..].iter().enumerate() {
                            builder.ins().stack_store(
                                target_config.pointer_type(),
                                arg,
                                slot,
                                (i * 8) as i32,
                            );
                        }
                        let argv = builder.ins().stack_addr(types::I64, slot, 0);
                        let argc = builder.ins().iconst(types::I64, args.len() as i64);
                        let op = builder.ins().iconst(types::I64, op as i64);
                        let call = builder
                            .ins()
                            .call(runtime, &[op, argv, argc, result_address, transfer]);
                        (call, Some(result_slot))
                    }
                    CallTarget::Direct(id) => {
                        let function = module.declare_func_in_func(functions[id.0], builder.func);
                        (builder.ins().call(function, &arguments), None)
                    }
                    CallTarget::Indirect(id) => {
                        let signature = builder.import_signature(language_signature(
                            module,
                            args.len(),
                            returns_value,
                        ));
                        let pointer = storage.read_value(&mut builder, id);
                        let call = builder.ins().call_indirect(signature, pointer, &arguments);
                        (call, None)
                    }
                };
                let code = builder.inst_results(call)[0];
                storage.write_value(&mut builder, status, code);
                if let (Some(result), Some(result_slot)) = (result, result_slot) {
                    // Load the C runtime's out parameter only after a successful call.
                    let success = builder.create_block();
                    // Poll writes a result on both yield and EOF. Preserve the
                    // original status for the loop and reject every other code.
                    let failed = if target == CallTarget::Runtime(Operation::StreamPoll) {
                        let yielded =
                            builder
                                .ins()
                                .icmp_imm_s(IntCC::Equal, code, i64::from(STREAM_YIELDED));
                        let ok = builder.ins().iconst(types::I32, EXIT_OK);
                        builder.ins().select(yielded, ok, code)
                    } else {
                        code
                    };
                    builder
                        .ins()
                        .brif(failed, blocks[failure.0], &[], success, &[]);
                    builder.switch_to_block(success);
                    let value = builder.ins().stack_load(
                        target_config.pointer_type(),
                        types::I64,
                        result_slot,
                        0,
                    );
                    storage.write_value(&mut builder, result, value);
                    builder.ins().jump(blocks[next.0], &[]);
                } else {
                    if let Some(result) = result {
                        let value = builder.inst_results(call)[1];
                        storage.write_value(&mut builder, result, value);
                    }
                    builder
                        .ins()
                        .brif(code, blocks[failure.0], &[], blocks[next.0], &[]);
                }
            }
            Terminator::Yield { value, resume, .. } => {
                let frame = storage.frame.expect("yield requires a stream function");
                let value = storage.read_value(&mut builder, value);
                let state = builder.ins().iconst(types::I64, resume.0 as i64);
                builder
                    .ins()
                    .store(MemFlagsData::new(), state, frame.words, 0);
                builder
                    .ins()
                    .store(MemFlagsData::new(), value, frame.result, 0);
                let status = builder.ins().iconst(types::I32, i64::from(STREAM_YIELDED));
                builder.ins().return_(&[status]);
            }
            Terminator::Return(value) => {
                let status = builder.ins().iconst(types::I32, EXIT_OK);
                let value = value.map(|id| storage.read_value(&mut builder, id));
                return_from_language_function(&mut builder, program.returns_value, status, value);
            }
            Terminator::Signal => {
                let call = builder.ins().call(pending_kind, &[transfer]);
                let kind = builder.inst_results(call)[0];
                let exception_status = builder
                    .ins()
                    .iconst(types::I32, i64::from(EXCEPTION_SIGNAL));
                let exit_status = builder.ins().iconst(types::I32, i64::from(EXIT_SIGNAL));
                let status = builder.ins().select(kind, exception_status, exit_status);
                return_from_language_function(&mut builder, program.returns_value, status, None);
            }
            Terminator::Unreachable => {
                builder.ins().trap(TrapCode::unwrap_user(1));
            }
        }
    }
    builder.seal_all_blocks();
    builder.finalize(target_config);
    Ok(())
}

struct Locations<'a> {
    source: &'a SourceFile,
    symbols: HashMap<usize, (DataId, i64)>,
}

fn emit_location(
    module: &mut ObjectModule,
    builder: &mut FunctionBuilder,
    locations: Option<&mut Locations<'_>>,
    span: Span,
) -> BackendResult<(Value, Value)> {
    if let Some(locations) = locations
        && span.end > span.start
    {
        let (id, len) = match locations.symbols.entry(span.start) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let bytes = locations.source.location(span.start).into_bytes();
                let len = bytes.len() as i64;
                let id = module.declare_anonymous_data(false, false)?;
                let mut data = DataDescription::new();
                data.define(bytes.into_boxed_slice());
                module.define_data(id, &data)?;
                *entry.insert((id, len))
            }
        };
        let length = builder.ins().iconst(types::I64, len);
        let symbol = module.declare_data_in_func(id, builder.func);
        Ok((builder.ins().symbol_value(types::I64, symbol), length))
    } else {
        let zero = builder.ins().iconst(types::I64, 0);
        Ok((zero, zero))
    }
}

fn return_from_language_function(
    builder: &mut FunctionBuilder,
    returns_value: bool,
    status: Value,
    value: Option<Value>,
) {
    if returns_value {
        // The caller uses the result only when the status is zero.
        let value = value.unwrap_or_else(|| builder.ins().iconst(types::I64, 0));
        builder.ins().return_(&[status, value]);
    } else {
        builder.ins().return_(&[status]);
    }
}

fn int_condition(op: Comparison) -> IntCC {
    match op {
        Comparison::Equal => IntCC::Equal,
        Comparison::NotEqual => IntCC::NotEqual,
        Comparison::Less => IntCC::SignedLessThan,
        Comparison::LessEqual => IntCC::SignedLessThanOrEqual,
        Comparison::Greater => IntCC::SignedGreaterThan,
        Comparison::GreaterEqual => IntCC::SignedGreaterThanOrEqual,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::{Object, ObjectSymbol};

    #[test]
    fn only_bounded_scalar_loops_get_an_idle_copy_in_a_managed_program() {
        let program = test_program(
            r#"func small(n: int) -> int
    let total = 0
    for i = 1 to n
        total += i
    next
    return total
endfunc
func straight(n: int) -> int
    return n + 1
endfunc
func calls(n: int) -> int
    let total = 0
    for i = 1 to n
        total += small(i)
    next
    return total
endfunc
func main()
    let values: int[] = [1]
    print(small(3), straight(4), calls(2), len(values))
endfunc"#,
        );
        assert_eq!(
            program
                .functions
                .iter()
                .filter(|f| f.can_skip_idle_gc_in_loop())
                .count(),
            1
        );
        let bytes = emit_object(&program).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();
        assert_eq!(
            file.symbols()
                .filter(|symbol| symbol.name().is_ok_and(|n| n.contains("xb_gc_busy_")))
                .count(),
            1
        );
    }

    #[test]
    fn grouped_switch_keys_count_toward_the_idle_copy_budget() {
        for (key_count, switch_count, eligible) in [(16, 1, true), (32, 2, false), (64, 1, false)] {
            let keys = (0..key_count)
                .map(|i| (i * 37).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let dispatch = format!("switch i\ncase {keys}\nresult = i\nendswitch\n");
            let program = test_program(&format!(
                "func classify(n: int) -> int\nlet result = 0\nfor i = 1 to n\n{}\n\
                 next\nreturn result\nendfunc\nfunc main()\nlet a = [0]\nprint(classify(len(a)))\nendfunc",
                dispatch.repeat(switch_count)
            ));
            let function = &program.functions[0];
            let entries: Vec<_> = function
                .blocks
                .iter()
                .filter_map(|block| match &block.terminator {
                    Some(Terminator::Switch { entries, .. }) => Some(entries.len()),
                    _ => None,
                })
                .collect();
            assert_eq!(entries, vec![key_count; switch_count]);
            assert_eq!(function.can_skip_idle_gc_in_loop(), eligible, "{entries:?}");
            let bytes = emit_object(&program).unwrap();
            let file = object::File::parse(bytes.as_slice()).unwrap();
            assert_eq!(
                file.symbols()
                    .any(|s| s.name().is_ok_and(|n| n.contains("xb_gc_busy_"))),
                eligible,
                "{entries:?}"
            );
        }
    }

    #[test]
    fn typed_json_record_shares_exception_cleanup_without_removing_release() {
        let fields: String = (0..64).map(|i| format!("    f{i}: str\n")).collect();
        let source = format!(
            "import json\nstruct Wide\n{fields}endstruct\nfunc main()\n    let row = json.decode[Wide](\"{{}}\")\n    print(json.encode(row))\nendfunc\n"
        );
        let program = xb_syntax::parse(&source).unwrap();
        let modules = [xb_semantic::Module {
            selected_imports: Vec::new(),
            program: &program,
            imports: [(
                "json".into(),
                xb_semantic::ModuleId::for_standard(xb_abi::standard::Module::Json),
            )]
            .into(),
        }];
        let hir = xb_semantic::analyze_project(&modules, &[xb_semantic::ModuleId(0)]).unwrap();
        let mir = xb_middle::lower(&hir);
        let helpers: Vec<_> = mir
            .functions
            .iter()
            .filter(|f| f.share_signal_cleanup)
            .collect();
        assert_eq!(helpers.len(), 2);
        for helper in helpers {
            let exits: Vec<_> = helper
                .blocks
                .iter()
                .filter(|b| matches!(b.terminator, Some(xb_middle::Terminator::Signal)))
                .collect();
            assert_eq!(exits.len(), 1);
            let cleared = exits[0].instructions.iter().filter_map(|inst| match inst {
                xb_middle::Instruction::ClearSlot { slot } => Some(*slot),
                _ => None,
            });
            assert!(cleared.eq(helper.managed_slots.iter().copied().rev()));
            assert!(helper.managed_slots.len() > 64);
        }
    }

    #[test]
    fn runtime_scratch_tracks_the_widest_call_without_overlapping_results() {
        let mut function = cranelift_codegen::ir::Function::new();
        let mut context = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut function, &mut context);
        let (mut args, mut result) = (None, None);
        let out = call_slot(&mut builder, &mut result, 8);
        let argv = call_slot(&mut builder, &mut args, 8);
        assert_ne!(argv, out);
        for size in [16, 4096, 8, 4104, 24] {
            assert_eq!(call_slot(&mut builder, &mut args, size), argv);
            assert_eq!(call_slot(&mut builder, &mut result, 8), out);
        }
        assert_eq!(builder.func.sized_stack_slots.len(), 2);
        assert_eq!(builder.func.sized_stack_slots[argv].size, 4104);
        assert_eq!(builder.func.sized_stack_slots[out].size, 8);
    }

    #[test]
    fn literal_bytes_are_shared_across_functions_but_keep_a_nonempty_address() {
        let program = test_program(
            r#"
func message() -> str
    return "共通"
endfunc
func main()
    print(message(), "共通", len(b"\xe5\x85\xb1\xe9\x80\x9a"), "", len(b""), len(b"\xff"))
endfunc"#,
        );
        assert_literal_data(&emit_object(&program).unwrap());
        #[cfg(all(target_arch = "x86_64", not(windows)))]
        assert_literal_data(&emit_for_target(&program, "main", WINDOWS_X64_TARGET, None).unwrap());
    }

    fn assert_literal_data(bytes: &[u8]) {
        use object::ObjectSection;
        let file = object::File::parse(bytes).unwrap();
        let data = file
            .sections()
            .filter(|section| {
                // COFF also marks relocation pointers (.rdata$.refptr) as read-only data.
                section.kind() == object::SectionKind::ReadOnlyData
                    && section.relocations().next().is_none()
            })
            .flat_map(|section| section.data().unwrap())
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(data, ["共通".as_bytes(), &[0, 0xff]].concat());
    }

    #[test]
    fn emits_native_object_and_runtime_symbols() {
        let source = "func main()\nlet a: int = 10\nprint((a + 20) + 1)\nendfunc";
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes = emit_object(&xb_middle::lower(&hir)).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();

        let format = match std::env::consts::OS {
            "macos" => object::BinaryFormat::MachO,
            "windows" => object::BinaryFormat::Coff,
            _ => object::BinaryFormat::Elf,
        };
        assert_eq!(file.format(), format);
        assert_eq!(file.kind(), object::ObjectKind::Relocatable);
        if let object::File::MachO64(macho) = &file {
            let version = macho.build_version().unwrap().unwrap();
            assert_eq!(
                version.platform.get(macho.endian()),
                object::macho::PLATFORM_MACOS,
            );
        }
        let arch = if cfg!(target_arch = "aarch64") {
            object::Architecture::Aarch64
        } else {
            object::Architecture::X86_64
        };
        assert_eq!(file.architecture(), arch);

        for (name, undefined) in [
            ("main", false),
            ("xb_user_main", false),
            ("xb_print_int", true),
            ("xb_report_runtime_error", true),
        ] {
            let symbol = file
                .symbols()
                .find(|symbol| symbol_name(symbol.name().ok(), name))
                .unwrap();
            assert_eq!(symbol.is_undefined(), undefined);
        }
    }

    #[test]
    fn emits_independent_sections_for_linker_gc() {
        let program = test_program(
            r#"func unused(n: int) -> int
    print("discard this literal")
    return n + 1
endfunc
func used(n: int) -> int
    print("keep this literal")
    return n + 2
endfunc
func main()
    let call = used
    print(call(3))
endfunc"#,
        );
        let bytes = emit_object(&program).unwrap();
        assert_linker_gc_sections(&bytes);
        let bundled = emit_standalone_object(&program).unwrap();
        assert_linker_gc_sections(&bundled);

        #[cfg(target_arch = "x86_64")]
        assert_linker_gc_sections(
            &emit_for_target(&program, "main", WINDOWS_X64_TARGET, None).unwrap(),
        );
    }

    fn assert_linker_gc_sections(bytes: &[u8]) {
        let file = object::File::parse(bytes).unwrap();
        let sections = file
            .symbols()
            .filter_map(|symbol| {
                let name = symbol.name().ok()?;
                let name = name.strip_prefix('_').unwrap_or(name);
                if name.starts_with("xb_fn_") || name == "xb_user_main" {
                    symbol.section_index()
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(sections.len() >= 3, "missing generated functions");
        for (i, section) in sections.iter().enumerate() {
            if file.format() == object::BinaryFormat::Elf {
                assert!(
                    !sections[..i].contains(section),
                    "ELF functions must have independent sections for linker GC"
                );
            } else {
                assert_eq!(*section, sections[0], "non-ELF layout must stay unchanged");
            }
        }

        use object::ObjectSection;
        let section_with_literal = |literal: &[u8]| {
            file.sections()
                .find(|section| {
                    section.kind() == object::SectionKind::ReadOnlyData
                        && section.data().is_ok_and(|bytes| {
                            bytes.windows(literal.len()).any(|part| part == literal)
                        })
                })
                .expect("missing literal data")
                .index()
        };
        let unused = section_with_literal(b"discard this literal");
        let used = section_with_literal(b"keep this literal");
        if file.format() == object::BinaryFormat::Elf {
            assert_ne!(unused, used, "ELF data must have independent sections");
        } else {
            assert_eq!(unused, used, "non-ELF data layout must stay unchanged");
        }
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn emits_windows_coff_for_functions_with_values_and_runtime_calls() {
        let source = "
func make_array(a: int, b: int, c: int, d: int, e: int) -> int[]
    return [a, b, c, d, e]
endfunc

func main()
    let call = make_array
    let values = call(1, 2, 3, 4, 5)
    print(values[4])
endfunc";
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes =
            emit_for_target(&xb_middle::lower(&hir), "main", WINDOWS_X64_TARGET, None).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();

        assert_eq!(file.format(), object::BinaryFormat::Coff);
        assert_eq!(file.architecture(), object::Architecture::X86_64);
        assert!(file.symbols().any(|symbol| {
            symbol.name().ok() == Some("xb_report_runtime_error") && symbol.is_undefined()
        }));
    }

    #[test]
    fn diagnostic_locations_are_shared_only_within_a_source_file() {
        use object::ObjectSection;
        let mut program = test_program(
            "func f(a: int) -> int\nreturn a + a + a\nendfunc\nfunc main()\nprint(f(1) + f(2))\nendfunc",
        );
        for path in ["one.xbn", "two.xbn"] {
            program.sources.push(SourceFile {
                path: path.into(),
                line_starts: vec![0, 2],
                source: "a\n文字😀12".into(),
            });
        }
        for (module, function) in program.functions.iter_mut().enumerate() {
            function.module = module;
            for instruction in function.blocks.iter_mut().flat_map(|b| &mut b.instructions) {
                if let Instruction::RecordFailure { span, .. } = instruction {
                    span.start = "a\n文字😀".len();
                    span.end = span.start + 1;
                }
            }
        }
        let bytes = emit_object(&program).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();
        let data = file
            .sections()
            .filter(|section| section.kind() == object::SectionKind::ReadOnlyData)
            .flat_map(|section| section.data().unwrap())
            .copied()
            .collect::<Vec<_>>();
        for location in ["one.xbn:2:4", "two.xbn:2:4"] {
            assert_eq!(
                data.windows(location.len())
                    .filter(|w| *w == location.as_bytes())
                    .count(),
                1
            );
        }
    }

    #[test]
    fn emits_integer_operators_without_numeric_runtime_calls() {
        let source = r#"
func arithmetic(a: int, b: int) -> int
    let values = [a]
    values[0] -= b
    values[0] *= b
    return a + b - a * b // b % a + (~a & b | a ^ b) + (a << b) + (a >> b)
endfunc

func main()
    print(arithmetic(8, 2))
endfunc
"#;
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes = emit_object(&xb_middle::lower(&hir)).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();

        assert!(
            !file
                .symbols()
                .any(|symbol| symbol_name(symbol.name().ok(), "xb_numeric_op")),
        );
    }

    #[test]
    fn length_uses_a_fixed_argument_without_changing_the_general_entry() {
        let source = r#"
func lengths(values: str[], buffer: bytes) -> int
    return len(values) + len(buffer)
endfunc

func main()
endfunc
"#;
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes = emit_object(&xb_middle::lower(&hir)).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();
        let imported = |name: &str| {
            file.symbols()
                .any(|symbol| symbol.is_undefined() && symbol_name(symbol.name().ok(), name))
        };
        assert!(imported("xb_collection_len"));
        assert!(!imported("xb_collection_op"));
    }

    #[test]
    fn emits_fixed_argument_calls_for_byte_index_and_literal_write() {
        let source = r#"
func access(buffer: bytes, index: int) -> byte
    buffer[index] = 255
    return buffer[index]
endfunc

func main()
endfunc
"#;
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes = emit_object(&xb_middle::lower(&hir)).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();

        for name in ["xb_bytes_get", "xb_bytes_set"] {
            assert!(file.symbols().any(|symbol| {
                symbol.is_undefined() && symbol_name(symbol.name().ok(), name)
            }), "missing call to {name}");
        }
        assert!(
            !file
                .symbols()
                .any(|symbol| symbol_name(symbol.name().ok(), "xb_collection_op"))
        );
    }

    #[test]
    fn emits_fixed_argument_calls_for_rank_one_arrays() {
        let source = r#"
func access(values: str[], index: int, next_index: int)
    values[index] = values[next_index]
endfunc

func main()
endfunc
"#;
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes = emit_object(&xb_middle::lower(&hir)).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();

        for name in ["xb_array_get", "xb_array_check_index", "xb_array_set"] {
            assert!(
                file.symbols()
                    .any(|symbol| symbol.is_undefined() && symbol_name(symbol.name().ok(), name)),
                "missing call to {name}"
            );
        }
        assert!(
            !file.symbols()
                .any(|symbol| symbol_name(symbol.name().ok(), "xb_collection_op"))
        );
    }

    #[test]
    fn updates_rank_one_array_without_separate_read_and_write() {
        let source = r#"
func update(values: int[], index: int, delta: int)
    values[index] += delta
endfunc

func main()
endfunc
"#;
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes = emit_object(&xb_middle::lower(&hir)).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();
        let calls = |name| {
            file.symbols()
                .any(|symbol| symbol.is_undefined() && symbol_name(symbol.name().ok(), name))
        };
        assert!(calls("xb_array_update"));
        for name in ["xb_array_get", "xb_array_check_index", "xb_array_set"] {
            assert!(!calls(name), "unexpected call to {name}");
        }
    }

    #[test]
    fn writes_rank_one_array_from_local_without_precheck() {
        let source = r#"
func replace(values: str[], index: int, replacement: str)
    values[index] = replacement
endfunc

func main()
endfunc
"#;
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze(&ast).unwrap();
        let bytes = emit_object(&xb_middle::lower(&hir)).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();

        assert!(file.symbols().any(|symbol| {
            symbol.is_undefined() && symbol_name(symbol.name().ok(), "xb_array_set")
        }));
        for name in ["xb_array_check_index", "xb_collection_op"] {
            assert!(
                !file
                    .symbols()
                    .any(|symbol| symbol_name(symbol.name().ok(), name)),
                "unexpected call to {name}"
            );
        }
    }

    fn test_program(source: &str) -> MirProgram {
        let ast = xb_syntax::parse(source).unwrap();
        let hir = xb_semantic::analyze_project(
            &[xb_semantic::Module {
                selected_imports: Vec::new(),
                program: &ast,
                imports: std::collections::HashMap::from([(
                    "system".into(),
                    xb_semantic::ModuleId::for_standard(xb_abi::standard::Module::System),
                )]),
            }],
            &[xb_semantic::ModuleId(0)],
        )
        .unwrap();
        xb_middle::lower(&hir)
    }

    #[test]
    fn entry_hooks_follow_clock_and_managed_storage_usage_across_all_functions() {
        for (source, managed, clock) in [
            ("func main()\nendfunc", false, false),
            ("func main()\nlet value = \"text\"\nendfunc", true, false),
            (
                "func numbers() -> stream[int]\nyield 1\nendfunc\nfunc main()\nendfunc",
                true,
                false,
            ),
            (
                "import system\nfunc main()\nprint(system.monotonic_ns())\nendfunc",
                false,
                true,
            ),
            (
                "import system\nfunc later() -> int\nreturn system.monotonic_ns()\nendfunc\nfunc main()\nendfunc",
                false,
                true,
            ),
            ("import system\nfunc main()\nendfunc", false, false),
        ] {
            let program = test_program(source);
            for emit in [emit_object, emit_standalone_object] {
                let bytes = emit(&program).unwrap();
                let file = object::File::parse(bytes.as_slice()).unwrap();
                for (name, required) in
                    [("xb_check_allocations", managed), ("xb_start_clock", clock)]
                {
                    assert_eq!(
                        file.symbols().any(|symbol| {
                            symbol_name(symbol.name().ok(), name) && symbol.is_undefined()
                        }),
                        required,
                        "{name}: {source}"
                    );
                }
            }
        }
    }

    #[test]
    fn native_and_bundled_objects_export_the_requested_entry_symbol() {
        let program = test_program("let total = 1\nfunc main()\nprint(total)\nendfunc");
        for (emit, entry, other) in [
            (
                emit_object as fn(&MirProgram) -> BackendResult<Vec<u8>>,
                "main",
                "xb_native_main",
            ),
            (emit_standalone_object, "xb_native_main", "main"),
        ] {
            let bytes = emit(&program).unwrap();
            let file = object::File::parse(bytes.as_slice()).unwrap();
            let exported = file
                .symbols()
                .find(|symbol| symbol_name(symbol.name().ok(), entry))
                .unwrap();
            assert!(!exported.is_undefined());
            assert!(exported.is_global());
            assert!(
                !file
                    .symbols()
                    .any(|symbol| symbol_name(symbol.name().ok(), other))
            );
            assert!(
                file.symbols()
                    .any(|symbol| symbol_name(symbol.name().ok(), "xb_user_main")
                        && !symbol.is_undefined())
            );
        }
    }

    #[test]
    fn macho_objects_keep_the_requested_deployment_version() {
        let target = if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else {
            "x86_64-apple-darwin"
        };
        let program = test_program("func main()\nendfunc");
        let bytes = emit_for_target(&program, "main", target, Some((12, 3))).unwrap();
        let object::File::MachO64(file) = object::File::parse(bytes.as_slice()).unwrap() else {
            panic!("expected Mach-O");
        };
        let version = file.build_version().unwrap().unwrap();
        assert_eq!(
            version.platform.get(file.endian()),
            object::macho::PLATFORM_MACOS
        );
        assert_eq!(version.minos.get(file.endian()), (12 << 16) | (3 << 8));
    }

    fn symbol_name(actual: Option<&str>, expected: &str) -> bool {
        let name = if cfg!(target_os = "macos") {
            actual.and_then(|name| name.strip_prefix('_'))
        } else {
            actual
        };
        name == Some(expected)
    }
}
