//! Called by the parent test in a real tmux tty, never by shipping code.

#[test]
#[ignore = "child entry; exercised by the native signs parent test"]
fn child() {
    let root = std::env::var("REOVIM_SIGN_ROOT").unwrap();
    let (kernel, _modules) = crate::server::boot(&root, &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let client = crate::local::Local::client(&kernel, None).unwrap();
    let loaded =
        crate::client::loaded(client).unwrap_or_else(|error| panic!("{error}"));
    if std::env::var("REOVIM_LOOKS_FIXTURE").unwrap() == "virtuals" {
        load_virtuals(&loaded.host);
    } else if std::env::var("REOVIM_LOOKS_FIXTURE").unwrap() == "signs" {
        load_signs(&loaded.host);
    }
    let fixture = std::env::var("REOVIM_LOOKS_FIXTURE").unwrap();
    let reads = (fixture == "yank").then(|| {
        reovim_rig::looks::counted(&loaded.host, "read-counter").unwrap()
    });
    let sampled = loaded.host.clone();
    let mut sample = String::new();
    let mut settled = false;
    let file = if fixture == "syntax-folds" { "note.rs" } else { "note" };
    let code = super::super::run(
        loaded,
        None,
        super::super::Names {
            dir: "",
            home: None,
            files: vec![(file, file)],
            told: Vec::new(),
        },
        None,
        None,
        &mut |admit| {
            if let Some(reads) = &reads {
                sample_reads(
                    &root,
                    &sampled,
                    reads.get(),
                    &mut sample,
                    &mut settled,
                );
            }
            Ok(super::super::terminal_input(admit, 0, None)?)
        },
        None,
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
                until: 0,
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
        column: 0,
        until: 0,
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

fn sample_reads(
    root: &str,
    host: &reovim_client::Host,
    reads: u64,
    sample: &mut String,
    settled: &mut bool,
) {
    use reovim_sdk::{cell, walk::ROOT};
    if !*settled
        && cell::resolve(&host.own(), ROOT, "/self/insert/resolve").is_ok()
    {
        std::fs::write(format!("{root}/settled"), b"resolver settled").unwrap();
        *settled = true;
    }
    let request =
        std::fs::read_to_string(format!("{root}/sample")).unwrap_or_default();
    if request == *sample {
        return;
    }
    *sample = request;
    std::fs::write(format!("{root}/sampled"), format!("{sample} {reads}"))
        .unwrap();
}
