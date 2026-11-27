mod streams;

use cranelift_codegen::ir::{
    AbiParam, InstBuilder, MemFlags, Signature, StackSlotData, StackSlotKind, TrapCode, Value,
    condcodes::IntCC, types,
};
use cranelift_codegen::settings::Configurable;
use cranelift_codegen::{isa, settings};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule, object};
use std::error::Error;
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
    if target == WINDOWS_X64_TARGET {
        // Touch each guard page when a frame spans multiple Windows stack pages.
        flags.set("enable_probestack", "true")?;
        flags.set("probestack_strategy", "inline")?;
    }
    let triple = target
        .parse()
        .map_err(|error| format!("ターゲット {target} を解釈できません: {error}"))?;
    let isa = isa::lookup(triple)?.finish(settings::Flags::new(flags))?;
    let mut module = ObjectModule::new(ObjectBuilder::new(isa, "xbn", default_libcall_names())?);
    let mut builder_context = FunctionBuilderContext::new();

    let mut print_sig = module.make_signature();
    print_sig.params.push(AbiParam::new(types::I64));
    let print = module.declare_function("xb_print_int", Linkage::Import, &print_sig)?;

    let mut ownership_sig = module.make_signature();
    ownership_sig.params.push(AbiParam::new(types::I64));
    let retain = module.declare_function("xb_retain", Linkage::Import, &ownership_sig)?;
    let release = module.declare_function("xb_release", Linkage::Import, &ownership_sig)?;
    let mut record_sig = module.make_signature();
    for ty in [types::I32, types::I64, types::I64, types::I32, types::I64] {
        record_sig.params.push(AbiParam::new(ty));
    }
    let record_failure =
        module.declare_function("xb_record_failure", Linkage::Import, &record_sig)?;
    let mut raise_sig = module.make_signature();
    raise_sig.params.extend([AbiParam::new(types::I64); 4]);
    let raise = module.declare_function("xb_raise", Linkage::Import, &raise_sig)?;
    let mut state_sig = module.make_signature();
    state_sig.params.push(AbiParam::new(types::I64));
    state_sig.returns.push(AbiParam::new(types::I64));
    let pending_kind = module.declare_function("xb_pending_kind", Linkage::Import, &state_sig)?;
    let take_pending = module.declare_function("xb_take_pending", Linkage::Import, &state_sig)?;
    let mut restore_sig = ownership_sig.clone();
    restore_sig.params.push(AbiParam::new(types::I64));
    let restore_pending =
        module.declare_function("xb_restore_pending", Linkage::Import, &restore_sig)?;
    let runtime_ids = RuntimeIds {
        retain,
        release,
        record_failure,
        raise,
        pending_kind,
        take_pending,
        restore_pending,
    };

    let mut report_sig = module.make_signature();
    report_sig.params.push(AbiParam::new(types::I32));
    report_sig.params.push(AbiParam::new(types::I64));
    report_sig.returns.push(AbiParam::new(types::I32));
    let report =
        module.declare_function("xb_report_runtime_error", Linkage::Import, &report_sig)?;

    let mut function_ids = Vec::with_capacity(program.functions.len());
    for (index, function) in program.functions.iter().enumerate() {
        let name = if index == program.entry.0 {
            "xb_user_main".into()
        } else {
            format!("xb_fn_{index}")
        };
        let sig = language_signature(
            &module,
            function.parameter_count,
            function.returns_value || function.yield_kind.is_some(),
        );
        let id = module.declare_function(&name, Linkage::Local, &sig)?;
        function_ids.push(id);
    }

    let mut globals = Vec::with_capacity(program.global_count);
    for index in 0..program.global_count {
        let id = module.declare_data(&format!("xb_global_{index}"), Linkage::Local, true, false)?;
        let mut data = DataDescription::new();
        data.define_zeroinit(16);
        data.set_align(8);
        module.define_data(id, &data)?;
        globals.push(id);
    }

    let entry_sig = status_signature(&module, 0);
    let check_allocations = if program
        .functions
        .iter()
        .any(|function| !function.managed_slots.is_empty() || function.yield_kind.is_some())
    {
        Some(module.declare_function("xb_check_allocations", Linkage::Import, &entry_sig)?)
    } else {
        None
    };
    let uses_clock = program
        .functions
        .iter()
        .flat_map(|function| &function.blocks)
        .any(|block| {
            matches!(
                block.terminator,
                Some(Terminator::Call {
                    target: CallTarget::Runtime(Operation::SystemMonotonic),
                    ..
                })
            )
        });
    let start_clock = if uses_clock {
        Some(module.declare_function(
            "xb_start_clock",
            Linkage::Import,
            &module.make_signature(),
        )?)
    } else {
        None
    };
    let main = module.declare_function(entry_symbol, Linkage::Export, &entry_sig)?;
    let user_main = function_ids[program.entry.0];

    let mut context = module.make_context();
    for (index, (function, id)) in program
        .functions
        .iter()
        .zip(function_ids.iter().copied())
        .enumerate()
    {
        let body = if let Some(kind) = function.yield_kind {
            let signature = status_signature(&module, 4);
            let resume = module.declare_function(
                &format!("xb_resume_{index}"),
                Linkage::Local,
                &signature,
            )?;
            context.func.signature = language_signature(&module, function.parameter_count, true);
            define_stream_factory(
                &mut module,
                &mut context.func,
                &mut builder_context,
                function,
                kind,
                resume,
            )?;
            module.define_function(id, &mut context)?;
            module.clear_context(&mut context);
            context.func.signature = signature;
            resume
        } else {
            context.func.signature =
                language_signature(&module, function.parameter_count, function.returns_value);
            id
        };
        let print_ref = module.declare_func_in_func(print, &mut context.func);
        define_body(
            &mut module,
            &mut context.func,
            &mut builder_context,
            function,
            &function_ids,
            &globals,
            print_ref,
            &runtime_ids,
            program.sources.get(function.module),
        )?;
        module.define_function(body, &mut context)?;
        module.clear_context(&mut context);
    }

    context.func.signature = entry_sig;
    {
        let user_main_ref = module.declare_func_in_func(user_main, &mut context.func);
        let report_ref = module.declare_func_in_func(report, &mut context.func);
        let start_clock = start_clock.map(|id| module.declare_func_in_func(id, &mut context.func));
        let check = check_allocations.map(|id| module.declare_func_in_func(id, &mut context.func));
        let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
        let entry = builder.create_block();
        builder.switch_to_block(entry);
        let transfer =
            builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let zero = builder.ins().iconst(types::I64, 0);
        builder.ins().stack_store(zero, transfer, 0);
        let address = builder.ins().stack_addr(types::I64, transfer, 0);
        if let Some(start_clock) = start_clock {
            builder.ins().call(start_clock, &[]);
        }
        let call = builder.ins().call(user_main_ref, &[address]);
        let status = builder.inst_results(call)[0];
        let report = builder.ins().call(report_ref, &[status, address]);
        let status = builder.inst_results(report)[0];
        let status = if let Some(check) = check {
            let call = builder.ins().call(check, &[]);
            let leaked = builder.inst_results(call)[0];
            builder.ins().select(leaked, leaked, status)
        } else {
            status
        };
        builder.ins().return_(&[status]);
        builder.seal_all_blocks();
        builder.finalize();
    }
    module.define_function(main, &mut context)?;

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

fn status_signature(module: &ObjectModule, parameter_count: usize) -> Signature {
    let mut signature = module.make_signature();
    signature
        .params
        .extend((0..parameter_count).map(|_| AbiParam::new(types::I64)));
    signature.returns.push(AbiParam::new(types::I32));
    signature
}

fn language_signature(
    module: &ObjectModule,
    parameter_count: usize,
    returns_value: bool,
) -> Signature {
    let mut signature = status_signature(module, parameter_count + 1);
    if returns_value {
        signature.returns.push(AbiParam::new(types::I64));
    }
    signature
}

struct RuntimeIds {
    retain: FuncId,
    release: FuncId,
    record_failure: FuncId,
    raise: FuncId,
    pending_kind: FuncId,
    take_pending: FuncId,
    restore_pending: FuncId,
}

struct Storage {
    variables: Vec<Variable>,
    values: Vec<Option<Value>>,
    frame: Option<StreamFrame>,
}

impl Storage {
    fn read_slot(&self, builder: &mut FunctionBuilder, slot: Slot) -> Value {
        if let Some(frame) = self.frame {
            builder.ins().load(
                types::I64,
                MemFlags::new(),
                frame.words,
                ((slot.0 + 1) * 8) as i32,
            )
        } else {
            builder.use_var(self.variables[slot.0])
        }
    }

    fn write_slot(&self, builder: &mut FunctionBuilder, slot: Slot, value: Value) {
        if let Some(frame) = self.frame {
            builder.ins().store(
                MemFlags::new(),
                value,
                frame.words,
                ((slot.0 + 1) * 8) as i32,
            );
        } else {
            builder.def_var(self.variables[slot.0], value);
        }
    }

    fn read_value(&self, builder: &mut FunctionBuilder, id: ValueId) -> Value {
        let value = self.values[id.0].expect("MIR value must be defined before use");
        if let Some(frame) = self.frame {
            let ty = builder.func.dfg.value_type(value);
            builder.ins().load(
                ty,
                MemFlags::new(),
                frame.words,
                ((frame.slot_count + id.0 + 1) * 8) as i32,
            )
        } else {
            value
        }
    }

    fn write_value(&mut self, builder: &mut FunctionBuilder, id: ValueId, value: Value) {
        if let Some(frame) = self.frame {
            builder.ins().store(
                MemFlags::new(),
                value,
                frame.words,
                ((frame.slot_count + id.0 + 1) * 8) as i32,
            );
        }
        self.values[id.0] = Some(value);
    }
}

fn define_body(
    module: &mut ObjectModule,
    func: &mut cranelift_codegen::ir::Function,
    builder_context: &mut FunctionBuilderContext,
    program: &MirFunction,
    functions: &[FuncId],
    globals: &[DataId],
    print_ref: cranelift_codegen::ir::FuncRef,
    runtime_ids: &RuntimeIds,
    source: Option<&SourceFile>,
) -> BackendResult<()> {
    let retain = module.declare_func_in_func(runtime_ids.retain, func);
    let release = module.declare_func_in_func(runtime_ids.release, func);
    let record_failure = module.declare_func_in_func(runtime_ids.record_failure, func);
    let raise = module.declare_func_in_func(runtime_ids.raise, func);
    let pending_kind = module.declare_func_in_func(runtime_ids.pending_kind, func);
    let take_pending = module.declare_func_in_func(runtime_ids.take_pending, func);
    let restore_pending = module.declare_func_in_func(runtime_ids.restore_pending, func);
    let mut builder = FunctionBuilder::new(func, builder_context);
    let blocks: Vec<_> = program
        .blocks
        .iter()
        .map(|_| builder.create_block())
        .collect();
    let order = program.reverse_postorder();
    let mut storage = Storage {
        variables: Vec::new(),
        values: vec![None; program.value_count],
        frame: None,
    };
    let transfer = if program.yield_kind.is_some() {
        let (frame, transfer) = stream_entry(&mut builder, program, &blocks, &order);
        storage.frame = Some(frame);
        transfer
    } else {
        // FunctionBuilder constructs SSA merge parameters for storage read across edges.
        storage.variables = (0..program.slot_count)
            .map(|_| builder.declare_var(types::I64))
            .collect();
        builder.append_block_params_for_function_params(blocks[0]);
        builder.switch_to_block(blocks[0]);
        let mut params = builder.block_params(blocks[0]).to_vec().into_iter();
        let transfer = params
            .next()
            .expect("language function has a transfer pointer");
        for (slot, param) in storage.variables.iter().zip(params) {
            builder.def_var(*slot, param);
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
                // Bookkeeping for a future runtime poll. v0.1.1 emits no machine instruction.
                Instruction::Safepoint => continue,
                Instruction::RecordFailure { code, span, caller } => {
                    let status = match code {
                        FailureCode::Immediate(code) => {
                            builder.ins().iconst(types::I32, code as i64)
                        }
                        FailureCode::Status(value) => storage.read_value(&mut builder, value),
                    };
                    let (address, length) = emit_location(module, &mut builder, source, span)?;
                    let caller = builder.ins().iconst(types::I32, i64::from(caller));
                    builder
                        .ins()
                        .call(record_failure, &[status, address, length, caller, transfer]);
                    continue;
                }
                Instruction::Raise { value, span } => {
                    let (address, length) = emit_location(module, &mut builder, source, span)?;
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
                    let id = module.declare_anonymous_data(false, false)?;
                    let mut data = DataDescription::new();
                    // A zero-length Rust slice still requires a valid address.
                    data.define(
                        if bytes.is_empty() {
                            vec![0]
                        } else {
                            bytes.clone()
                        }
                        .into_boxed_slice(),
                    );
                    module.define_data(id, &data)?;
                    let symbol = module.declare_data_in_func(id, builder.func);
                    (dst, builder.ins().global_value(types::I64, symbol))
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
                    let address = builder.ins().global_value(types::I64, symbol);
                    (
                        dst,
                        builder.ins().load(types::I64, MemFlags::new(), address, 0),
                    )
                }
                Instruction::StoreGlobal {
                    global,
                    value,
                    initialize,
                } => {
                    let symbol = module.declare_data_in_func(globals[global.0], builder.func);
                    let address = builder.ins().global_value(types::I64, symbol);
                    let value = storage.read_value(&mut builder, value);
                    builder.ins().store(MemFlags::new(), value, address, 0);
                    if initialize {
                        let initialized = builder.ins().iconst(types::I8, 1);
                        builder.ins().store(
                            MemFlags::new(),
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
                    let address = builder.ins().global_value(types::I64, symbol);
                    let value = builder.ins().load(types::I64, MemFlags::new(), address, 0);
                    builder.ins().call(release, &[value]);
                    let zero = builder.ins().iconst(types::I64, 0);
                    builder.ins().store(MemFlags::new(), zero, address, 0);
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
                let failed = builder.ins().icmp_imm(IntCC::Equal, operand, i64::MIN);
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
                let address = builder.ins().global_value(types::I64, symbol);
                let initialized =
                    builder
                        .ins()
                        .load(types::I8, MemFlags::new(), address, GLOBAL_INITIALIZED);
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
                    CallTarget::Runtime(op) => {
                        let runtime = module.declare_function(
                            op.runtime_symbol(),
                            Linkage::Import,
                            &status_signature(module, 5),
                        )?;
                        let runtime = module.declare_func_in_func(runtime, builder.func);
                        let result_slot = builder.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ));
                        let result_address = builder.ins().stack_addr(types::I64, result_slot, 0);
                        let slot = builder.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            (args.len().max(1) * 8) as u32,
                            3,
                        ));
                        for (i, &arg) in arguments[1..].iter().enumerate() {
                            builder.ins().stack_store(arg, slot, (i * 8) as i32);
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
                    builder
                        .ins()
                        .brif(code, blocks[failure.0], &[], success, &[]);
                    builder.switch_to_block(success);
                    let value = builder.ins().stack_load(types::I64, result_slot, 0);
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
                builder.ins().store(MemFlags::new(), state, frame.words, 0);
                builder.ins().store(MemFlags::new(), value, frame.result, 0);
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
    builder.finalize();
    Ok(())
}

fn emit_location(
    module: &mut ObjectModule,
    builder: &mut FunctionBuilder,
    source: Option<&SourceFile>,
    span: Span,
) -> BackendResult<(Value, Value)> {
    if let Some(source) = source
        && span.end > span.start
    {
        let bytes = source.location(span.start).into_bytes();
        let length = builder.ins().iconst(types::I64, bytes.len() as i64);
        let id = module.declare_anonymous_data(false, false)?;
        let mut data = DataDescription::new();
        data.define(bytes.into_boxed_slice());
        module.define_data(id, &data)?;
        let symbol = module.declare_data_in_func(id, builder.func);
        Ok((builder.ins().global_value(types::I64, symbol), length))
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

    fn symbol_name(actual: Option<&str>, expected: &str) -> bool {
        let name = if cfg!(target_os = "macos") {
            actual.and_then(|name| name.strip_prefix('_'))
        } else {
            actual
        };
        name == Some(expected)
    }
}
