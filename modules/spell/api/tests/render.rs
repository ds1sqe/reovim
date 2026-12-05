//! Generated host declarations must match their API source.

#[test]
fn committed_renderings_match() {
    assert_eq!(
        include_str!("../spell.spell_open.fipe"),
        reovim_spell_api::spell_open::text("spell")
    );
    assert_eq!(
        include_str!("../spell.spell_personal.fipe"),
        reovim_spell_api::spell_personal::text("spell")
    );
    assert_eq!(
        include_str!("../spell.spell.fipe"),
        reovim_spell_api::spell::text("spell")
    );
    assert_eq!(
        include_str!("../spell.spell_query.fipe"),
        reovim_spell_api::spell_query::text("spell")
    );
    assert_eq!(
        include_str!("../spell.spell_format.fipe"),
        reovim_spell_api::spell_format::text("spell")
    );
}
