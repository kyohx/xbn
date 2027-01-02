use super::*;

pub(super) struct RuntimeIds {
    pub print: FuncId,
    pub report: FuncId,
    pub check_allocations: Option<FuncId>,
    pub gc: Option<GcHooks>,
    pub finish_threads: Option<FuncId>,
    pub start_clock: Option<FuncId>,
    pub retain: FuncId,
    pub release: FuncId,
    pub record_failure: FuncId,
    pub raise: FuncId,
    pub pending_kind: FuncId,
    pub take_pending: FuncId,
    pub restore_pending: FuncId,
}

pub(super) struct GcHooks {
    pub has_work: Option<DataId>,
    pub local_pending: Option<FuncId>,
    pub safe_point: FuncId,
    pub exit_step: FuncId,
}

impl RuntimeIds {
    pub fn declare(module: &mut ObjectModule, program: &MirProgram) -> BackendResult<Self> {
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
        let pending_kind =
            module.declare_function("xb_pending_kind", Linkage::Import, &state_sig)?;
        let take_pending =
            module.declare_function("xb_take_pending", Linkage::Import, &state_sig)?;
        let mut restore_sig = ownership_sig.clone();
        restore_sig.params.push(AbiParam::new(types::I64));
        let restore_pending =
            module.declare_function("xb_restore_pending", Linkage::Import, &restore_sig)?;

        let mut report_sig = module.make_signature();
        report_sig.params.push(AbiParam::new(types::I32));
        report_sig.params.push(AbiParam::new(types::I64));
        report_sig.returns.push(AbiParam::new(types::I32));
        let report =
            module.declare_function("xb_report_runtime_error", Linkage::Import, &report_sig)?;

        let entry_sig = status_signature(module, 0);
        let check_allocations = if !program.libraries.imports.is_empty()
            || program
                .functions
                .iter()
                .any(|function| !function.managed_slots.is_empty() || function.yield_kind.is_some())
        {
            Some(module.declare_function("xb_check_allocations", Linkage::Import, &entry_sig)?)
        } else {
            None
        };
        // Only a closed scalar program can rule out pending GC. A separately
        // compiled library must service work left by its caller, even when its
        // own functions never allocate. Scalar loops still use their idle path.
        let gc = if check_allocations.is_some() || program.libraries.cleanup.is_some() {
            let sig = module.make_signature();
            Some(GcHooks {
                has_work: (!program.uses_threads)
                    .then(|| module.declare_data("xb_gc_has_work", Linkage::Import, true, false))
                    .transpose()?,
                local_pending: if program.uses_threads {
                    let mut sig = module.make_signature();
                    sig.returns.push(AbiParam::new(types::I64));
                    Some(module.declare_function("xb_gc_local_pending", Linkage::Import, &sig)?)
                } else {
                    None
                },
                safe_point: module.declare_function("xb_gc_safe_point", Linkage::Import, &sig)?,
                exit_step: module.declare_function("xb_gc_exit_step", Linkage::Import, &sig)?,
            })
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
        let start_clock =
            if uses_clock || program.uses_threads || !program.libraries.imports.is_empty() {
                Some(module.declare_function(
                    "xb_start_clock",
                    Linkage::Import,
                    &module.make_signature(),
                )?)
            } else {
                None
            };
        let finish_threads = program
            .uses_threads
            .then(|| module.declare_function("xb_thread_finish_main", Linkage::Import, &entry_sig))
            .transpose()?;
        Ok(Self {
            finish_threads,
            print,
            report,
            retain,
            release,
            record_failure,
            raise,
            pending_kind,
            take_pending,
            restore_pending,
            check_allocations,
            gc,
            start_clock,
        })
    }
}

pub(super) fn status_signature(module: &ObjectModule, parameter_count: usize) -> Signature {
    let mut signature = module.make_signature();
    signature
        .params
        .extend((0..parameter_count).map(|_| AbiParam::new(types::I64)));
    signature.returns.push(AbiParam::new(types::I32));
    signature
}

pub(super) fn language_signature(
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
