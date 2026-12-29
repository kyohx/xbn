//! Cranelift's private ABI may return two register values. Libraries export a
//! C function with one status return and a caller-owned output word instead.
use super::*;

fn abi(module: &ObjectModule, f: &MirFunction) -> Signature {
    // transfer pointer, language arguments/receiver, non-null out pointer
    status_signature(module, f.parameter_count + 2)
}

pub(super) fn import_bridge(
    module: &mut ObjectModule,
    bcx: &mut FunctionBuilderContext,
    local: FuncId,
    f: &MirFunction,
    name: &str,
    attempt: Option<(DataId, i64)>,
) -> BackendResult<()> {
    let public = module.declare_function(name, Linkage::Import, &abi(module, f))?;
    let mut ctx = module.make_context();
    ctx.func.signature = language_signature(module, f.parameter_count, f.returns_value);
    let config = module.target_config();
    let callee = module.declare_func_in_func(public, &mut ctx.func);
    let mut b = FunctionBuilder::new(&mut ctx.func, bcx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let mut args = b.block_params(entry).to_vec();
    let slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
    let zero = b.ins().iconst(types::I64, 0);
    b.ins().stack_store(types::I64, zero, slot, 0);
    let addr = b.ins().stack_addr(types::I64, slot, 0);
    args.push(addr);
    if let Some((counter, ordinal)) = attempt {
        // A failed initializer may already own globals or native resources.
        let counter = module.declare_data_in_func(counter, b.func);
        let addr = b.ins().symbol_value(types::I64, counter);
        let ordinal = b.ins().iconst(types::I64, ordinal);
        b.ins().store(MemFlagsData::trusted(), ordinal, addr, 0);
    }
    let call = b.ins().call(callee, &args);
    let status = b.inst_results(call)[0];
    if f.returns_value {
        let val = b.ins().stack_load(types::I64, types::I64, slot, 0);
        b.ins().return_(&[status, val]);
    } else {
        b.ins().return_(&[status]);
    }
    b.seal_all_blocks();
    b.finalize(config);
    module.define_function(local, &mut ctx)?;
    Ok(())
}

pub(super) fn export_bridge(
    module: &mut ObjectModule,
    bcx: &mut FunctionBuilderContext,
    local: FuncId,
    f: &MirFunction,
    name: &str,
) -> BackendResult<()> {
    let mut ctx = module.make_context();
    ctx.func.signature = abi(module, f);
    let public = module.declare_function(name, Linkage::Export, &ctx.func.signature)?;
    let config = module.target_config();
    let callee = module.declare_func_in_func(local, &mut ctx.func);
    let mut b = FunctionBuilder::new(&mut ctx.func, bcx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let mut args = b.block_params(entry).to_vec();
    let address = args.pop().unwrap();
    let call = b.ins().call(callee, &args);
    let results = b.inst_results(call).to_vec();
    if let Some(&result) = results.get(1) {
        let publish = b.create_block();
        let done = b.create_block();
        let ok = b.ins().icmp_imm_s(IntCC::Equal, results[0], 0);
        b.ins().brif(ok, publish, &[], done, &[]);
        b.switch_to_block(publish);
        b.ins().store(MemFlagsData::new(), result, address, 0);
        b.ins().jump(done, &[]);
        b.switch_to_block(done);
    }
    b.ins().return_(&[results[0]]);
    b.seal_all_blocks();
    b.finalize(config);
    module.define_function(public, &mut ctx)?;
    Ok(())
}

/// An inert callable symbol ties the exact API bytes to this object.
pub(super) fn define_signature(
    module: &mut ObjectModule,
    bcx: &mut FunctionBuilderContext,
    name: &str,
) -> BackendResult<()> {
    let mut ctx = module.make_context();
    ctx.func.signature = module.make_signature();
    let id = module.declare_function(name, Linkage::Export, &ctx.func.signature)?;
    let mut b = FunctionBuilder::new(&mut ctx.func, bcx);
    let entry = b.create_block();
    b.switch_to_block(entry);
    b.ins().return_(&[]);
    b.seal_all_blocks();
    b.finalize(module.target_config());
    module.define_function(id, &mut ctx)?;
    Ok(())
}

/// Process startup attempts a prefix of the imported modules. Remember how far
/// it got before invoking each hook, including one that fails partway through.
pub(super) struct Lifecycle {
    counter: DataId,
    initializers: HashMap<usize, i64>,
    finalizers: Vec<FuncId>,
}
impl Lifecycle {
    pub(super) fn declare(
        module: &mut ObjectModule,
        hooks: &[(xb_middle::FunctionId, xb_middle::FunctionId)],
        functions: &[FuncId],
    ) -> BackendResult<Option<Self>> {
        if hooks.is_empty() {
            return Ok(None);
        }
        let counter = module.declare_anonymous_data(true, false)?;
        let mut data = DataDescription::new();
        data.define_zeroinit(8);
        data.set_align(8);
        module.define_data(counter, &data)?;
        let initializers = hooks
            .iter()
            .enumerate()
            .map(|(i, (init, _))| (init.0, (i + 1) as i64))
            .collect();
        let finalizers = hooks.iter().map(|(_, drop)| functions[drop.0]).collect();
        Ok(Some(Self {
            counter,
            initializers,
            finalizers,
        }))
    }

    pub(super) fn attempt(&self, index: usize) -> Option<(DataId, i64)> {
        self.initializers
            .get(&index)
            .map(|ordinal| (self.counter, *ordinal))
    }

    /// Run cleanup hooks in reverse order. Keep the first failure or explicit
    /// exit; release later errors without truncating the cleanup sequence.
    pub(super) fn finish(
        &self,
        module: &mut ObjectModule,
        b: &mut FunctionBuilder,
        mut status: Value,
        transfer: Value,
        release: FuncId,
    ) -> Value {
        let count = module.declare_data_in_func(self.counter, b.func);
        let release = module.declare_func_in_func(release, b.func);
        let count_ptr = b.ins().symbol_value(types::I64, count);
        let count = b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), count_ptr, 0);
        let zero = b.ins().iconst(types::I64, 0);
        b.ins().store(MemFlagsData::trusted(), zero, count_ptr, 0);
        let slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let isolated = b.ins().stack_addr(types::I64, slot, 0);
        for (i, hook) in self.finalizers.iter().enumerate().rev() {
            let run = b.create_block();
            let next = b.create_block();
            b.append_block_param(next, types::I32);
            let attempted = b
                .ins()
                .icmp_imm_s(IntCC::UnsignedGreaterThan, count, i as i64);
            b.ins().brif(attempted, run, &[], next, &[status.into()]);
            b.switch_to_block(run);
            b.ins().stack_store(types::I64, zero, slot, 0);
            let hook = module.declare_func_in_func(*hook, b.func);
            let call = b.ins().call(hook, &[isolated]);
            let hook_status = b.inst_results(call)[0];
            let hook_value = b.ins().stack_load(types::I64, types::I64, slot, 0);
            let original = b
                .ins()
                .load(types::I64, MemFlagsData::trusted(), transfer, 0);
            let had_error = b.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
            let keep = b.ins().select(had_error, original, hook_value);
            let discard = b.ins().select(had_error, hook_value, zero);
            b.ins().store(MemFlagsData::trusted(), keep, transfer, 0);
            b.ins().call(release, &[discard]);
            let result = b.ins().select(had_error, status, hook_status);
            b.ins().jump(next, &[result.into()]);
            b.switch_to_block(next);
            status = b.block_params(next)[0];
        }
        status
    }
}
