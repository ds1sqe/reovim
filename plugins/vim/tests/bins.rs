//! The declarations of the `:` commands.

use std::collections::BTreeMap;

use reovim_plugin_vim::bins::declared;

#[test]
fn a_name_and_version_stand_for_one_declaration() {
    let mut known = BTreeMap::new();
    for (command, decl) in declared() {
        let hash = decl.hash();
        let first = *known.entry((decl.api.clone(), decl.ver)).or_insert(hash);
        assert_eq!(first, hash, "{command}: {} v{}", decl.api, decl.ver);
        assert!(!decl.methods.is_empty(), "{command} is called");
    }
}
