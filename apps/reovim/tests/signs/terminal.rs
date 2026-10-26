//! Called by the parent test in a real tmux tty, never by shipping code.

#[test]
#[ignore = "child entry; exercised by the native signs parent test"]
fn child() {
    use reovim_host::term;

    let root = std::env::var("REOVIM_SIGN_ROOT").unwrap();
    let (kernel, _modules) = crate::server::boot(&root, &[])
        .unwrap_or_else(|error| panic!("{error}"));
    let client = crate::local::Local::client(&kernel, None).unwrap();
    let loaded =
        crate::client::loaded(client).unwrap_or_else(|error| panic!("{error}"));
    if std::env::var("REOVIM_LOOKS_FIXTURE").unwrap() == "virtuals" {
        load_virtuals(&loaded.host);
    } else {
        load_signs(&loaded.host);
    }
    let code = super::super::run(
        loaded,
        None,
        ("", &["note".into()]),
        None,
        &mut || Ok(term::poll(0)?),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(code, 0);
}

fn load_signs(host: &reovim_client::Host) {
    use reovim_client_api::looks::Sign;
    for (name, glyph, priority) in
        [("low-sign", "+", 10), ("high-sign", "H", 100)]
    {
        reovim_rig::looks::signs(
            host,
            name,
            vec![Sign {
                line: 1,
                glyph: glyph.into(),
                look: reovim_sdk::sgr::GREEN,
                priority,
            }],
        )
        .unwrap();
    }
}

fn load_virtuals(host: &reovim_client::Host) {
    use reovim_client_api::looks::Virtual as V;
    let item = |at, placement, text: &str| V {
        at,
        placement,
        text: text.into(),
        style: reovim_sdk::sgr::GREEN,
        priority: 0,
    };
    reovim_rig::looks::virtuals(
        host,
        "virtuals",
        vec![
            item(0, V::ABOVE, "above"),
            item(6, V::COL, "<hint>"),
            item(0, V::EOL, "diagnostic"),
            item(0, V::BELOW, "below"),
        ],
    )
    .unwrap();
}
