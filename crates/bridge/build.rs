fn main() {
    println!("cargo:rerun-if-changed=ui/agents.slint");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
        slint_build::compile_with_config("ui/agents.slint", config)
            .expect("the agents interface compiles");
    }
}
