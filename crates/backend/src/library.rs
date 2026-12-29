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
