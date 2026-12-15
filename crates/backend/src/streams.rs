use super::{BackendResult, EXIT_OK, StreamLayout};
use cranelift_codegen::ir::{
    AbiParam, Block, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, TrapCode, Value,
    types,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Switch};
use cranelift_module::{DataDescription, FuncId, Linkage, Module};
use cranelift_object::ObjectModule;
use xb_middle::{BlockId, MirFunction, Terminator};

pub(super) fn define_stream_factory(
    module: &mut ObjectModule,
    func: &mut cranelift_codegen::ir::Function,
    builder_context: &mut FunctionBuilderContext,
    program: &MirFunction,
    kind: i64,
    resume: FuncId,
    layout: &StreamLayout,
) -> BackendResult<()> {
    let target_config = module.target_config();
    let mut signature = module.make_signature();
    signature.params.extend([AbiParam::new(types::I64); 7]);
    signature.returns.push(AbiParam::new(types::I64));
    let create = module.declare_function("xb_stream_new", Linkage::Import, &signature)?;
    let create = module.declare_func_in_func(create, func);
    let resume = module.declare_func_in_func(resume, func);

    let metadata_id = module.declare_anonymous_data(false, false)?;
    let mut metadata = DataDescription::new();
    let words: Vec<_> = program
        .managed_slots
        .iter()
        .flat_map(|slot| {
            (layout.slots[slot.0].expect("managed slot belongs to frame") as u64).to_le_bytes()
        })
        .collect();
    metadata.define(if words.is_empty() { vec![0; 8] } else { words }.into_boxed_slice());
    metadata.set_align(8);
    module.define_data(metadata_id, &metadata)?;
    let metadata = module.declare_data_in_func(metadata_id, func);

    let mut builder = FunctionBuilder::new(func, builder_context);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let arguments = builder.block_params(entry)[1..].to_vec();
    let args = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        (arguments.len().max(1) * 8) as u32,
        3,
    ));
    for (index, value) in arguments.into_iter().enumerate() {
        builder.ins().stack_store(
            target_config.pointer_type(),
            value,
            args,
            (index * 8) as i32,
        );
    }
    let resume = builder.ins().func_addr(types::I64, resume);
    let frame_size = builder.ins().iconst(types::I64, layout.words as i64);
    let managed_slots = builder.ins().symbol_value(types::I64, metadata);
    let managed_count = builder
        .ins()
        .iconst(types::I64, program.managed_slots.len() as i64);
    let args = builder.ins().stack_addr(types::I64, args, 0);
    let argc = builder
        .ins()
        .iconst(types::I64, program.parameter_count as i64);
    let kind = builder.ins().iconst(types::I64, kind);
    let call = builder.ins().call(
        create,
        &[
            resume,
            frame_size,
            managed_slots,
            managed_count,
            args,
            argc,
            kind,
        ],
    );
    let result = builder.inst_results(call)[0];
    let status = builder.ins().iconst(types::I32, EXIT_OK);
    builder.ins().return_(&[status, result]);
    builder.seal_all_blocks();
    builder.finalize(target_config);
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct StreamFrame<'a> {
    pub(super) words: Value,
    pub(super) result: Value,
    pub(super) layout: &'a StreamLayout,
}

pub(super) fn stream_entry<'a>(
    builder: &mut FunctionBuilder,
    program: &MirFunction,
    blocks: &[Block],
    order: &[BlockId],
    layout: &'a StreamLayout,
) -> (StreamFrame<'a>, Value) {
    // The actual entry must precede every dispatch destination in the layout.
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let [words, closing, result, transfer] = builder.block_params(entry) else {
        unreachable!("stream callback takes four arguments");
    };
    let (words, closing, result, transfer) = (*words, *closing, *result, *transfer);
    let state = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), words, 0);
    let invalid = builder.create_block();
    let mut select = Switch::new();
    select.set_entry(0, blocks[0]);
    let mut dispatches = Vec::new();
    for id in order {
        if let Some(Terminator::Yield { resume, close, .. }) = program.blocks[id.0].terminator {
            let dispatch = builder.create_block();
            select.set_entry(resume.0 as u128, dispatch);
            dispatches.push((dispatch, blocks[resume.0], blocks[close.0]));
        }
    }
    select.emit(builder, state, invalid);
    for (dispatch, resume, close) in dispatches {
        builder.switch_to_block(dispatch);
        builder.ins().brif(closing, close, &[], resume, &[]);
    }
    builder.switch_to_block(invalid);
    builder.ins().trap(TrapCode::unwrap_user(1));
    (
        StreamFrame {
            words,
            result,
            layout,
        },
        transfer,
    )
}
