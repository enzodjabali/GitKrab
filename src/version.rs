pub const VERSION: &str = match option_env!("VERSION") {
    Some(version) => version,
    None => "dev",
};
