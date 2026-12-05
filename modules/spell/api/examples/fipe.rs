//! Render the Spell Fipe declarations from their typed Rust source.
//! Run: cargo run -p reovim-spell-api --example fipe -- --write

fn main() {
    let source = reovim_spell_api::spell_personal::text("spell");
    if std::env::args().nth(1).as_deref() != Some("--write") {
        print!("{source}");
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for (name, text) in [
        ("spell.spell_open.fipe", reovim_spell_api::spell_open::text("spell")),
        ("spell.spell_personal.fipe", source),
        ("spell.spell.fipe", reovim_spell_api::spell::text("spell")),
        (
            "spell.spell_query.fipe",
            reovim_spell_api::spell_query::text("spell"),
        ),
        (
            "spell.spell_format.fipe",
            reovim_spell_api::spell_format::text("spell"),
        ),
    ] {
        std::fs::write(root.join(name), text).unwrap();
    }
}
