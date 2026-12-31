use mobi::bookmarks::{BookmarkPosition, BookmarkStore, compute_file_sha256};
use tempfile::TempDir;

#[test]
fn bookmarks_persist_per_document_and_survive_renames_and_recompiles() {
    let dir = TempDir::new().unwrap();
    let store_path = dir.path().join("bookmarks.json");
    let pdf_a = dir.path().join("paper_v1.pdf");
    let pdf_b = dir.path().join("other.pdf");

    std::fs::write(&pdf_a, b"%PDF-1.4\n%content-alpha\n%%EOF\n").unwrap();
    std::fs::write(&pdf_b, b"%PDF-1.4\n%content-beta\n%%EOF\n").unwrap();

    let hash_a = compute_file_sha256(&pdf_a).unwrap();
    let hash_b = compute_file_sha256(&pdf_b).unwrap();

    {
        let mut store = BookmarkStore::load_or_create(&store_path).unwrap();
        store
            .set_bookmark(
                &pdf_a,
                &hash_a,
                'a',
                BookmarkPosition {
                    page: 3,
                    y_ratio: 0.42,
                    x_ratio: 0.1,
                    zoom: 1.25,
                    updated_at: 0,
                },
            )
            .unwrap();
        store
            .set_bookmark(
                &pdf_a,
                &hash_a,
                'Z',
                BookmarkPosition {
                    page: 7,
                    y_ratio: 0.88,
                    x_ratio: 0.0,
                    zoom: 1.5,
                    updated_at: 0,
                },
            )
            .unwrap();
        store
            .set_bookmark(
                &pdf_b,
                &hash_b,
                'a',
                BookmarkPosition {
                    page: 1,
                    y_ratio: 0.15,
                    x_ratio: 0.0,
                    zoom: 1.0,
                    updated_at: 0,
                },
            )
            .unwrap();
    }

    // Reload from disk and verify isolation between unrelated PDFs.
    let mut store = BookmarkStore::load_or_create(&store_path).unwrap();
    let got_a = store.get_bookmark(&pdf_a, &hash_a, 'a').unwrap().unwrap();
    assert_eq!(got_a.page, 3);
    assert!((got_a.y_ratio - 0.42).abs() < 1e-6);

    let got_upper = store.get_bookmark(&pdf_a, &hash_a, 'Z').unwrap().unwrap();
    assert_eq!(got_upper.page, 7);

    let got_b = store.get_bookmark(&pdf_b, &hash_b, 'a').unwrap().unwrap();
    assert_eq!(got_b.page, 1);

    // Simulate renaming/moving pdf_a -> renamed.pdf (same content hash, new path)
    let pdf_renamed = dir.path().join("renamed_paper.pdf");
    std::fs::rename(&pdf_a, &pdf_renamed).unwrap();
    let got_after_rename = store
        .get_bookmark(&pdf_renamed, &hash_a, 'a')
        .unwrap()
        .expect("bookmark must survive rename via content hash");
    assert_eq!(got_after_rename.page, 3);

    // Simulate recompiling pdf_renamed (same path, new content hash)
    std::fs::write(&pdf_renamed, b"%PDF-1.4\n%content-alpha-recompiled\n%%EOF\n").unwrap();
    let new_hash = compute_file_sha256(&pdf_renamed).unwrap();
    assert_ne!(new_hash, hash_a);
    let got_after_recompile = store
        .get_bookmark(&pdf_renamed, &new_hash, 'a')
        .unwrap()
        .expect("bookmark must survive recompilation at same path");
    assert_eq!(got_after_recompile.page, 3);

    // Deleting an individual bookmark removes only that slot and persists across reloads.
    assert!(store.delete_bookmark(&pdf_renamed, &new_hash, 'a').unwrap());
    assert!(!store.delete_bookmark(&pdf_renamed, &new_hash, 'a').unwrap());
    let reloaded = BookmarkStore::load_or_create(&store_path).unwrap();
    let remaining = reloaded.list_bookmarks(&pdf_renamed, &new_hash);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].letter, 'Z');
}
