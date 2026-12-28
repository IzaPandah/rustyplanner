fn main() {
    // Icona e versione di planner.exe. Il file .res è già pronto (`installer/planner.rc`): per compilare non serve altro.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let res = std::path::absolute("../../installer/planner.res").expect("percorso");
        println!("cargo:rerun-if-changed={}", res.display());
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
    let config = slint_build::CompilerConfiguration::new()
        // "fluent" segue il tema scelto nelle impostazioni.
        .with_style("fluent".into())
        .with_bundled_translations("../../lang")
        // Una sola tabella per Slint e Rust: niente contesto col nome del componente.
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/main.slint", config).expect("interfaccia");
}
