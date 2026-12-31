//! Names of the C-callable library ABI. Length-prefix user-controlled components
//! so underscores in module, type and member names cannot introduce collisions.
pub fn symbol(
    module: &str,
    kind: &str,
    owner: &str,
    name: &str,
    ordinal: usize,
    arity: usize,
) -> String {
    format!(
        "xbn1_{}_{module}_{kind}_{}_{owner}_{}_{name}_{ordinal}_{arity}",
        module.len(),
        owner.len(),
        name.len()
    )
}

pub mod record;
pub mod copy;
pub mod view;
