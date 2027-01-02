use super::*;

pub(super) fn define(
    module: &mut ObjectModule,
    builder_context: &mut FunctionBuilderContext,
    symbol: &str,
    user_main: FuncId,
    runtime: &RuntimeIds,
    lifecycle: Option<&library::Lifecycle>,
) -> BackendResult<()> {
    let target_config = module.target_config();
    let entry_sig = status_signature(module, 0);
    let main = module.declare_function(symbol, Linkage::Export, &entry_sig)?;
    let mut context = module.make_context();
    context.func.signature = entry_sig;
    {
        let user_main_ref = module.declare_func_in_func(user_main, &mut context.func);
        let report_ref = module.declare_func_in_func(runtime.report, &mut context.func);
        let start_clock = runtime
            .start_clock
            .map(|id| module.declare_func_in_func(id, &mut context.func));
        let exit_step = runtime
            .gc
            .as_ref()
            .map(|gc| module.declare_func_in_func(gc.exit_step, &mut context.func));
        let finish_threads = runtime
            .finish_threads
            .map(|id| module.declare_func_in_func(id, &mut context.func));
        let check = runtime
            .check_allocations
            .map(|id| module.declare_func_in_func(id, &mut context.func));
        let mut builder = FunctionBuilder::new(&mut context.func, builder_context);
        let entry = builder.create_block();
        builder.switch_to_block(entry);
        let transfer =
            builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
        let zero = builder.ins().iconst(types::I64, 0);
        builder
            .ins()
            .stack_store(target_config.pointer_type(), zero, transfer, 0);
        let address = builder.ins().stack_addr(types::I64, transfer, 0);
        if let Some(start_clock) = start_clock {
            builder.ins().call(start_clock, &[]);
        }
        let call = builder.ins().call(user_main_ref, &[address]);
        let status = builder.inst_results(call)[0];
        // Main's language cleanup has already released its globals and locals.
        // Drain workers before external library finalizers.
        let worker_status = finish_threads.map(|finish| {
            let call = builder.ins().call(finish, &[]);
            builder.inst_results(call)[0]
        });
        let status = match lifecycle {
            Some(lifecycle) => {
                lifecycle.finish(module, &mut builder, status, address, runtime.release)
            }
            None => status,
        };
        let report = builder.ins().call(report_ref, &[status, address]);
        let reported = builder.inst_results(report)[0];
        let status = if let Some(worker_status) = worker_status {
            // Preserve explicit exit(0) as well as nonzero main/cleanup errors.
            let main_failed = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
            builder.ins().select(main_failed, reported, worker_status)
        } else {
            reported
        };
        // Language cleanup and diagnostic rendering are complete. Keep the
        // final status, and never turn program exit into a full GC drain.
        if let Some(exit_step) = exit_step {
            builder.ins().call(exit_step, &[]);
        }
        let status = if let Some(check) = check {
            let call = builder.ins().call(check, &[]);
            let leaked = builder.inst_results(call)[0];
            builder.ins().select(leaked, leaked, status)
        } else {
            status
        };
        builder.ins().return_(&[status]);
        builder.seal_all_blocks();
        builder.finalize(target_config);
    }
    module.define_function(main, &mut context)?;
    Ok(())
}
