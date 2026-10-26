//! Called by the parent test in a real tmux tty, never by shipping code.

#[test]
#[ignore = "child entry; exercised by the native signs parent test"]
fn child() {
    use reovim_client_api::looks::Sign;
    use reovim_host::term;
    use reovim_sdk::sgr;

    let root = std::env::var("REOVIM_SIGN_ROOT").unwrap();
    let (kernel, _modules) = crate::server::boot(&root, &[])
        .unwrap_or_else(|error| panic!("{error}"));
    let client = crate::local::Local::client(&kernel, None).unwrap();
    let loaded =
        crate::client::loaded(client).unwrap_or_else(|error| panic!("{error}"));
    for (name, glyph, priority) in
        [("low-sign", "+", 10), ("high-sign", "H", 100)]
    {
        reovim_rig::signs::load(
            &loaded.host,
            name,
            vec![Sign {
                line: 1,
                glyph: glyph.into(),
                look: sgr::GREEN,
                priority,
            }],
        )
        .unwrap();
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
