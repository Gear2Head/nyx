fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        .with_bundled_translations("../../translations");
    slint_build::compile_with_config("ui/clip.slint", config).expect("the clip interface compiles");
}
