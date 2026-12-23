//! The apis a script may `use` by the names their crates give them.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::Decl;

/// One api as a script names it, `home.api`.
#[derive(Clone)]
pub struct Api {
    pub home: String,
    pub decl: Decl,
    /// Its Fipe module.
    pub text: String,
}

/// The declarations linked with this crate, documented by their source.
/// One that is only served is found on the tree by `crate::published`.
pub fn apis() -> Vec<Api> {
    use reovim_client_api as client;
    use reovim_git_api as git;
    use reovim_text_api as text;
    let mut apis = Vec::new();
    let mut add = |home: &'static str, decl, text| {
        apis.push(Api { home: home.into(), decl, text });
    };
    add("client", client::clipboard::decl(), client::clipboard::text("client"));
    add("git", git::git_open::decl(), git::git_open::text("git"));
    add("git", git::git_memory::decl(), git::git_memory::text("git"));
    add("git", git::repository::decl(), git::repository::text("git"));
    add("git", git::result::decl(), git::result::text("git"));
    add(
        "mesh",
        reovim_mesh_api::mesh_open::decl(),
        reovim_mesh_api::mesh_open::text("mesh"),
    );
    add(
        "mesh",
        reovim_mesh_api::mesh::decl(),
        reovim_mesh_api::mesh::text("mesh"),
    );
    add("text", text::open::decl(), text::open::text("text"));
    add("text", text::text::decl(), text::text::text("text"));
    add("text", text::history::decl(), text::history::text("text"));
    add("text", text::publish::decl(), text::publish::text("text"));
    add("text", text::refresh::decl(), text::refresh::text("text"));
    add(
        "search",
        reovim_search_api::search::decl(),
        reovim_search_api::search::text("search"),
    );
    spell_apis(&mut add);
    chrome_apis(&mut add);
    add("client", client::keyboard::decl(), client::keyboard::text("client"));
    add(
        "client",
        client::keyboard_consumer::decl(),
        client::keyboard_consumer::text("client"),
    );
    add(
        "client",
        client::windows::windows::decl(),
        client::windows::windows::text("client"),
    );
    add(
        "client",
        client::windows::tabs::decl(),
        client::windows::tabs::text("client"),
    );
    add(
        "client",
        client::windows::window_looks::decl(),
        client::windows::window_looks::text("client"),
    );
    add("client", client::window::decl(), client::window::text("client"));
    add("client", client::display::decl(), client::display::text("client"));
    add("client", client::looks::decl(), client::looks::text("client"));
    add("client", client::folds::decl(), client::folds::text("client"));
    add("client", client::directory::decl(), client::directory::text("client"));
    add(
        "client",
        client::windows::command_line::decl(),
        client::windows::command_line::text("client"),
    );
    add("client", client::open::decl(), client::open::text("client"));
    add("client", client::buffers::decl(), client::buffers::text("client"));
    add("client", client::draft::decl(), client::draft::text("client"));
    add("client", client::resolver::decl(), client::resolver::text("client"));
    add("client", client::pairs::decl(), client::pairs::text("client"));
    add("client", client::saving::decl(), client::saving::text("client"));
    add("client", client::git::decl(), client::git::text("client"));
    add(
        "client",
        client::diagnostics::decl(),
        client::diagnostics::text("client"),
    );
    add("client", client::exec::decl(), client::exec::text("client"));
    add("client", client::execution::decl(), client::execution::text("client"));
    add("client", client::notebook::decl(), client::notebook::text("client"));
    add("client", client::jobs::decl(), client::jobs::text("client"));
    add("client", client::job::decl(), client::job::text("client"));
    add(
        "sdk",
        reovim_sdk::progress::progress::decl(),
        reovim_sdk::progress::progress::text("sdk"),
    );
    add("client", client::analysis::decl(), client::analysis::text("client"));
    add("sdk", reovim_sdk::env::env::decl(), reovim_sdk::env::env::text("sdk"));
    apis
}

fn spell_apis(add: &mut impl FnMut(&'static str, Decl, String)) {
    use reovim_spell_api as spell;
    add("spell", spell::spell_open::decl(), spell::spell_open::text("spell"));
    add(
        "spell",
        spell::spell_personal::decl(),
        spell::spell_personal::text("spell"),
    );
    add("spell", spell::spell::decl(), spell::spell::text("spell"));
    add("spell", spell::spell_query::decl(), spell::spell_query::text("spell"));
    add(
        "spell",
        spell::spell_format::decl(),
        spell::spell_format::text("spell"),
    );
}

fn chrome_apis(add: &mut impl FnMut(&'static str, Decl, String)) {
    use reovim_client_api as client;
    add(
        "client",
        client::chrome::regions::decl(),
        client::chrome::regions::text("client"),
    );
    add(
        "client",
        client::chrome::minibuffer::decl(),
        client::chrome::minibuffer::text("client"),
    );
    add(
        "client",
        client::chrome::prompt::decl(),
        client::chrome::prompt::text("client"),
    );
    add(
        "client",
        client::chrome::messages::decl(),
        client::chrome::messages::text("client"),
    );
    add(
        "client",
        client::chrome::notification::decl(),
        client::chrome::notification::text("client"),
    );
    add(
        "client",
        client::chrome::theme::decl(),
        client::chrome::theme::text("client"),
    );
}
