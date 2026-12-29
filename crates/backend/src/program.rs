use super::*;

pub(super) struct ProgramSymbols {
    pub functions: Vec<FuncId>,
    pub globals: Vec<DataId>,
    pub lifecycle: Option<library::Lifecycle>,
}

impl ProgramSymbols {
    pub fn declare(module: &mut ObjectModule, program: &MirProgram) -> BackendResult<Self> {
        let mut function_ids = Vec::with_capacity(program.functions.len());
        for (index, function) in program.functions.iter().enumerate() {
            let name = if index == program.entry.0 {
                "xb_user_main".into()
            } else {
                format!("xb_fn_{index}")
            };
            let sig = language_signature(
                module,
                function.parameter_count,
                function.returns_value || function.yield_kind.is_some(),
            );
            let id = module.declare_function(&name, Linkage::Local, &sig)?;
            function_ids.push(id);
        }

        let mut globals = Vec::with_capacity(program.global_count);
        for index in 0..program.global_count {
            let id =
                module.declare_data(&format!("xb_global_{index}"), Linkage::Local, true, false)?;
            let mut data = DataDescription::new();
            data.define_zeroinit(16);
            data.set_align(8);
            module.define_data(id, &data)?;
            globals.push(id);
        }

        let lifecycle =
            library::Lifecycle::declare(module, &program.libraries.lifecycle, &function_ids)?;
        Ok(Self {
            lifecycle,
            functions: function_ids,
            globals,
        })
    }

    pub fn define(
        &self,
        module: &mut ObjectModule,
        builder_context: &mut FunctionBuilderContext,
        program: &MirProgram,
        runtime_ids: &RuntimeIds,
    ) -> BackendResult<()> {
        // The MIR owns the bytes for the lifetime of this object.
        let mut literals = HashMap::new();
        let mut context = module.make_context();
        let mut locations: Vec<_> = program
            .sources
            .iter()
            .map(|source| Locations {
                source,
                symbols: HashMap::new(),
            })
            .collect();
        for (index, (function, id)) in program
            .functions
            .iter()
            .zip(self.functions.iter().copied())
            .enumerate()
        {
            if let Some(name) = program.libraries.imports.get(&index) {
                let attempt = self
                    .lifecycle
                    .as_ref()
                    .and_then(|hooks| hooks.attempt(index));
                library::import_bridge(module, builder_context, id, function, name, attempt)?;
                continue;
            }
            if let Some(name) = program.libraries.exports.get(&index) {
                library::export_bridge(module, builder_context, id, function, name)?;
            }
            let layout = function
                .yield_kind
                .map(|kind| (kind, StreamLayout::new(function)));
            let body = if let Some((kind, layout)) = &layout {
                let signature = status_signature(module, 4);
                let resume = module.declare_function(
                    &format!("xb_resume_{index}"),
                    Linkage::Local,
                    &signature,
                )?;
                context.func.signature = language_signature(module, function.parameter_count, true);
                define_stream_factory(
                    module,
                    &mut context.func,
                    builder_context,
                    function,
                    kind.word(),
                    resume,
                    layout,
                )?;
                module.define_function(id, &mut context)?;
                module.clear_context(&mut context);
                context.func.signature = signature;
                resume
            } else {
                context.func.signature =
                    language_signature(module, function.parameter_count, function.returns_value);
                id
            };
            // Short scalar loops need no repeated poll when entered idle. The
            // alternate body preserves every safe point and the normal signal ABI.
            let signature = context.func.signature.clone();
            let polled = if runtime_ids.gc.is_some() && function.can_skip_idle_gc_in_loop() {
                Some(module.declare_function(
                    &format!("xb_gc_busy_{index}"),
                    Linkage::Local,
                    &signature,
                )?)
            } else {
                None
            };
            for (symbol, fallback) in
                std::iter::once((body, polled)).chain(polled.map(|busy| (busy, None)))
            {
                context.func.signature = signature.clone();
                let print_ref = module.declare_func_in_func(runtime_ids.print, &mut context.func);
                define_body(
                    module,
                    &mut context.func,
                    builder_context,
                    function,
                    layout.as_ref().map(|(_, layout)| layout),
                    &self.functions,
                    &self.globals,
                    &mut literals,
                    print_ref,
                    runtime_ids,
                    fallback,
                    locations.get_mut(function.module),
                )?;
                module.define_function(symbol, &mut context)?;
                module.clear_context(&mut context);
            }
        }

        Ok(())
    }
}
