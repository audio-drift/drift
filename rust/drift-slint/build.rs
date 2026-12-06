//! Compiles `ui/main.slint` to Rust; `fluent-dark` styles the search field and the list.

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/main.slint", config).expect("ui/main.slint compiles");
}
