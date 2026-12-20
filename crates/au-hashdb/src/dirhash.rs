//! Berechnung von Verzeichnis-, Inhalts- und Header-Hashes (rein rechnerisch,
//! ohne Datenbankzugriff).

use au_core::hash::{Blake3Hash, tree_hash};

use crate::types::DirRecord;

/// Berechnet für jedes Verzeichnis (und die Wurzel mit leerem `rel_path`) den
/// Baum-Hash seines Teilbaums.
///
/// Eingabe: `(kodierter relativer Pfad, BLAKE3, Größe)` je Datei; Trenner ist
/// `/` (siehe `au_core::pathenc::encode_rel_path`), die Reihenfolge ist egal.
/// Der Hash eines Verzeichnisses ist `tree_hash` über die Einträge **relativ
/// zu diesem Verzeichnis** – derselbe Teilbaum ergibt also in zwei Archiven
/// (auch unter anderem Namen/Ort) denselben Hash. Der Hash der Wurzel
/// entspricht [`compute_content_hash`].
///
/// Laufzeit O(n log n + Σ Tiefe): Nach dem Sortieren bilden alle Dateien
/// unterhalb eines Verzeichnisses einen zusammenhängenden Bereich, der per
/// Binärsuche bestimmt wird. Das Ergebnis ist nach `rel_path` sortiert.
pub fn compute_dir_hashes<P: AsRef<[u8]>>(files: &[(P, Blake3Hash, u64)]) -> Vec<DirRecord> {
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        files[a]
            .0
            .as_ref()
            .cmp(files[b].0.as_ref())
            .then_with(|| files[a].1.cmp(&files[b].1))
    });
    let paths: Vec<&[u8]> = order.iter().map(|&i| files[i].0.as_ref()).collect();
    // prefix[k] = Summe der Größen der ersten k sortierten Dateien
    let mut prefix = Vec::with_capacity(order.len() + 1);
    prefix.push(0u64);
    for &i in &order {
        prefix.push(prefix.last().copied().unwrap_or(0) + files[i].2);
    }

    let range_hash = |lo: usize, hi: usize, strip: usize| -> DirRecord {
        let hash = tree_hash((lo..hi).map(|k| (&paths[k][strip..], files[order[k]].1)));
        DirRecord {
            rel_path: Vec::new(),
            tree_hash: hash,
            file_count: (hi - lo) as u64,
            total_size: prefix[hi] - prefix[lo],
        }
    };

    let mut out = Vec::new();
    out.push(range_hash(0, paths.len(), 0));

    let mut prev: &[u8] = &[];
    let mut key: Vec<u8> = Vec::new();
    for &path in &paths {
        for (i, _) in path.iter().enumerate().filter(|&(_, &b)| b == b'/') {
            if i == 0 {
                continue;
            }
            // Verzeichnis path[..i] schon über den Vorgänger gesehen?
            // (Zusammenhängender Bereich ⇒ es genügt der direkte Vorgänger.)
            if prev.len() > i && prev[..=i] == path[..=i] {
                continue;
            }
            key.clear();
            key.extend_from_slice(&path[..=i]);
            let lo = paths.partition_point(|p| *p < key.as_slice());
            *key.last_mut().expect("nicht leer") = b'0'; // '/' + 1
            let hi = paths.partition_point(|p| *p < key.as_slice());
            let mut rec = range_hash(lo, hi, i + 1);
            rec.rel_path = path[..i].to_vec();
            out.push(rec);
        }
        prev = path;
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

/// Inhalts-Hash eines Archivs: `tree_hash` über alle `(Pfad, Hash)`.
pub fn compute_content_hash<P: AsRef<[u8]>>(files: &[(P, Blake3Hash, u64)]) -> Blake3Hash {
    tree_hash(files.iter().map(|(p, h, _)| (p.as_ref(), *h)))
}

/// Header-Signatur: BLAKE3 (Kontext `autounpacker header-signature v1`) über
/// die nach `(Pfad, Größe, CRC)` sortierten Einträge
/// `u64-LE-Pfadlänge || Pfad || u64-LE-Größe || u8(CRC vorhanden) || u32-LE-CRC`.
/// Erlaubt Duplikaterkennung aus dem Inhaltsverzeichnis des Archivs, noch vor
/// dem Entpacken. Verzeichniseinträge sollten nicht übergeben werden.
pub fn header_signature<P, I>(entries: I) -> Blake3Hash
where
    P: AsRef<[u8]>,
    I: IntoIterator<Item = (P, u64, Option<u32>)>,
{
    let mut v: Vec<(P, u64, Option<u32>)> = entries.into_iter().collect();
    v.sort_by(|a, b| {
        a.0.as_ref()
            .cmp(b.0.as_ref())
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    let mut h = blake3::Hasher::new_derive_key("autounpacker header-signature v1");
    for (p, size, crc) in &v {
        let p = p.as_ref();
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
        h.update(&size.to_le_bytes());
        h.update(&[u8::from(crc.is_some())]);
        h.update(&crc.unwrap_or(0).to_le_bytes());
    }
    Blake3Hash::from(h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(s: &str) -> Blake3Hash {
        Blake3Hash::of(s.as_bytes())
    }

    fn find<'a>(d: &'a [DirRecord], p: &str) -> &'a DirRecord {
        d.iter().find(|r| r.rel_path == p.as_bytes()).expect(p)
    }

    #[test]
    fn dirs_root_and_nested() {
        let files = vec![
            ("a/x.txt", h("x"), 1u64),
            ("a/b/y.txt", h("y"), 2),
            ("a/b/c/z.txt", h("z"), 4),
            ("top.txt", h("t"), 8),
        ];
        let d = compute_dir_hashes(&files);
        let paths: Vec<&[u8]> = d.iter().map(|r| r.rel_path.as_slice()).collect();
        assert_eq!(paths, [&b""[..], b"a", b"a/b", b"a/b/c"]);
        assert_eq!(d[0].file_count, 4);
        assert_eq!(d[0].total_size, 15);
        assert_eq!(d[0].tree_hash, compute_content_hash(&files));
        assert_eq!(find(&d, "a").file_count, 3);
        assert_eq!(find(&d, "a").total_size, 7);
        assert_eq!(find(&d, "a/b").total_size, 6);
        assert_eq!(find(&d, "a/b/c").file_count, 1);
        assert_eq!(find(&d, "a/b/c").tree_hash, tree_hash([("z.txt", h("z"))]));
        assert_eq!(
            find(&d, "a").tree_hash,
            tree_hash([
                ("x.txt", h("x")),
                ("b/y.txt", h("y")),
                ("b/c/z.txt", h("z"))
            ])
        );
    }

    #[test]
    fn same_subtree_in_two_archives_same_hash() {
        let a = vec![
            ("musik/album/01.mp3", h("1"), 10u64),
            ("musik/album/02.mp3", h("2"), 20),
            ("readme.txt", h("r"), 1),
        ];
        let b = vec![
            ("anderer ordner/kopie/02.mp3", h("2"), 20u64),
            ("anderer ordner/kopie/01.mp3", h("1"), 10),
            ("sonst.nfo", h("n"), 3),
        ];
        let da = compute_dir_hashes(&a);
        let db = compute_dir_hashes(&b);
        assert_eq!(
            find(&da, "musik/album").tree_hash,
            find(&db, "anderer ordner/kopie").tree_hash
        );
        assert_ne!(da[0].tree_hash, db[0].tree_hash);
    }

    #[test]
    fn order_independent_and_siblings_with_similar_names() {
        // '-' und '.' sortieren vor '/', dürfen den Bereich nicht verfälschen.
        let files = vec![
            ("a-b/1", h("1"), 1u64),
            ("a/x", h("x"), 1),
            ("a.c/2", h("2"), 1),
            ("a/y", h("y"), 1),
            ("a0/3", h("3"), 1),
        ];
        let mut rev = files.clone();
        rev.reverse();
        assert_eq!(compute_dir_hashes(&files), compute_dir_hashes(&rev));
        let d = compute_dir_hashes(&files);
        assert_eq!(find(&d, "a").file_count, 2);
        assert_eq!(find(&d, "a-b").file_count, 1);
        assert_eq!(find(&d, "a.c").file_count, 1);
        assert_eq!(find(&d, "a0").file_count, 1);
        assert_eq!(
            find(&d, "a").tree_hash,
            tree_hash([("x", h("x")), ("y", h("y"))])
        );
    }

    #[test]
    fn unicode_paths() {
        let files = vec![
            (
                "测试 archiv (1)/ü datei.txt".as_bytes().to_vec(),
                h("u"),
                5u64,
            ),
            (
                "测试 archiv (1)/日本語/b c.txt".as_bytes().to_vec(),
                h("j"),
                6,
            ),
        ];
        let d = compute_dir_hashes(&files);
        assert_eq!(find(&d, "测试 archiv (1)").file_count, 2);
        assert_eq!(find(&d, "测试 archiv (1)/日本語").total_size, 6);
    }

    #[test]
    fn no_files_and_flat_files() {
        let none: Vec<(&str, Blake3Hash, u64)> = Vec::new();
        let d = compute_dir_hashes(&none);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].file_count, 0);
        let flat = vec![("a.txt", h("a"), 1u64), ("b.txt", h("b"), 2)];
        assert_eq!(compute_dir_hashes(&flat).len(), 1);
    }

    #[test]
    fn header_signature_properties() {
        let s1 = header_signature([("b", 2u64, Some(7u32)), ("a", 1, None)]);
        let s2 = header_signature([("a", 1u64, None), ("b", 2, Some(7))]);
        assert_eq!(s1, s2);
        assert_ne!(s1, header_signature([("a", 1u64, None), ("b", 2, Some(8))]));
        assert_ne!(s1, header_signature([("a", 1u64, None), ("b", 3, Some(7))]));
        assert_ne!(
            s1,
            header_signature([("a", 1u64, Some(0)), ("b", 2, Some(7))])
        );
        assert_ne!(s1, header_signature([("a", 1u64, None)]));
    }
}
