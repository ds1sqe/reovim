//! Assert the facade's named working-memory bounds while draining a tree.
use super::*;
use reovim_rig::Rig;

#[test]
fn large_tree_streams_without_retaining_formatted_output() {
    let rig = Rig::new("grep-working-memory");
    for index in 0..2048 {
        rig.file(&format!("f{index:04}"), b"needle needle\n");
    }
    rig.load("search", reovim_module_search::boot("")).unwrap();
    let host = rig.host();
    let ctx = host.own();
    let root = cell::resolve(&ctx, ROOT, "/module/fs/root").unwrap();
    let mut job = Directory::new(&ctx, root, "needle", false).unwrap();
    let mut tail = Vec::new();
    let mut first = true;
    for _ in 0..100_000 {
        let output = job.read(&ctx, Stream::Out, CHUNK, None).unwrap();
        if let Read::Data(bytes) = &output {
            check_rows(bytes, &mut first);
            tail = bytes.clone();
        }
        assert_bounds(&job);
        let errors = job.read(&ctx, Stream::Err, CHUNK, None).unwrap();
        assert!(!matches!(errors, Read::Data(_)), "{errors:?}");
        if output == Read::Eof {
            break;
        }
    }
    assert_eq!(job.status, Status::Exited(0));
    assert_eq!(tail, b"f2047:1:8:needle needle\n");
    job.close(&ctx);
}

fn check_rows(bytes: &[u8], first: &mut bool) {
    if *first {
        assert_eq!(bytes, b"f0000:1:1:needle needle\n");
        *first = false;
    }
    assert!(bytes.ends_with(b"needle needle\n"));
}

fn assert_bounds(job: &Directory) {
    assert!(job.queue.len() <= 32);
    assert!(job.outcomes.len() <= 256);
    assert!(job.output.iter().all(|pipe| pipe.len() <= CHUNK as usize));
    if let Some(line) = &job.line {
        line.assert_bound();
    }
}
