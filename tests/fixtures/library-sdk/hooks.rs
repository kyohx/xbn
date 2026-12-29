//! Observable native lifecycle hooks for the integration test only.
pub fn record(name: &str) -> Result<(), xb_library_sdk::Error> {
    let Ok(actions) = std::env::var("XBN_TEST_SDK_HOOKS") else {
        return Ok(());
    };
    eprintln!("hook:{name}");
    for action in actions.split(',') {
        match action.split_once('=') {
            Some((hook, "panic")) if hook == name => panic!("{name}"),
            Some((hook, "error")) if hook == name => {
                return Err(xb_library_sdk::Error::value(name));
            }
            _ => {}
        }
    }
    Ok(())
}
