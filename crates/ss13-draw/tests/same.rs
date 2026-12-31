//! The colours that come back from a real OpenGL. Without any (as in most sandboxes) there is nothing to test.
use ss13_draw::{Api, Gpu, Pixels, Plane, Shadow, Step, ADD, MULTIPLY, SUBTRACT};

#[test]
fn colours_and_places() {
    let mut gpu = match Gpu::new(Api::OpenGl, true) {
        Ok(g) => g,
        Err(e) if e == "no graphics chip" => return eprintln!("not tested: {e}"),
        Err(e) => panic!("{e}"),
    };
    let sheet = Pixels::new((0..8 * 8).map(|i| if i % 8 < 4 { [100, 200, 50, 255] } else { [64, 64, 64, 128] }).collect());
    let one = |at, mode, px: &'static [[u8; 4]]| Step { px, stride: 0, size: (2, 2), at, mode, key: None };
    let steps = [
        Step { px: &sheet, stride: 8, size: (4, 8), at: (0, 0), mode: 0, key: sheet.key(0) },
        Step { px: &sheet[4..], stride: 8, size: (4, 2), at: (-1, 0), mode: 0, key: sheet.key(4) },
        one((0, 2), ADD, &[[100, 100, 100, 255]]),
        one((0, 4), MULTIPLY, &[[128, 128, 128, 255]]),
        one((0, 6), SUBTRACT, &[[10, 10, 60, 255]]),
    ];
    let dot = [one((20, 20), 0, &[[255; 4]])];
    let hole = [one((20, 20), 0, &[[255; 4]])];
    let plane = |steps, masks, hidden, shadow| Plane { steps, apart: Some(0), shadow, masks, hidden };
    let near = |a: &[u8], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
    // Several times: more than can be on their way at once.
    for _ in 0..5 {
        let shadow = Shadow { color: [255, 0, 0], alpha: 255, weights: &[i16::MAX], at: (3, 0), grow: false };
        let px = gpu.draw(40, 30, &[Plane { apart: None, ..plane(&steps, vec![], false, None) }, plane(&dot, vec![2], false, Some(shadow)), plane(&hole, vec![], true, None)]).unwrap();
        let at = |x: usize, y: usize| &px[(y * 40 + x) * 4..][..4];
        assert!(near(at(0, 0), [114, 164, 89, 255]), "{:?}", at(0, 0));
        assert!(near(at(0, 2), [200, 255, 150, 255]) && near(at(0, 4), [50, 100, 25, 255]) && near(at(0, 6), [90, 190, 0, 255]) && near(at(3, 3), [100, 200, 50, 255]));
        assert_eq!((at(5, 0), at(20, 20), at(23, 20), at(39, 29)), (&[0, 0, 0, 255][..], &[0, 0, 0, 255][..], &[0, 0, 0, 255][..], &[0, 0, 0, 255][..]), "cut out, and so without a shadow");
        let shadow = Shadow { color: [255, 0, 0], alpha: 255, weights: &[i16::MAX], at: (3, 0), grow: false };
        let px = gpu.draw(40, 30, &[plane(&dot, vec![], false, Some(shadow))]).unwrap();
        let at = |x: usize, y: usize| &px[(y * 40 + x) * 4..][..4];
        assert!(near(at(20, 20), [255; 4]) && near(at(23, 20), [255, 0, 0, 255]) && near(at(26, 20), [0, 0, 0, 255]));
    }
    assert!(gpu.broken().is_none());
}

#[test]
fn sizes() {
    let Ok(mut gpu) = Gpu::new(Api::OpenGl, true) else { return };
    let px: &[[u8; 4]] = &[[200, 0, 0, 255], [0, 0, 200, 255]];
    let half = |n: usize| Step { px: &px[n..], stride: 0, size: (10, 20), at: (n as i32 * 10, 0), mode: 0, key: None };
    let steps = [half(0), half(1)];
    let planes = [Plane { steps: &steps, apart: None, shadow: None, masks: vec![], hidden: false }];
    assert_eq!(gpu.draw(20, 20, &planes).unwrap().len(), 20 * 20 * 4);
    gpu.shown = Some((30, 30));
    let big = gpu.draw(20, 20, &planes).unwrap();
    assert_eq!(big.len(), 30 * 30 * 4);
    // Two plain halves, and at most one pixel in between.
    assert!((0..30).all(|y| (0..30).all(|x| x == 15 || x == 14 || big[(y * 30 + x) * 4..][..4] == px[(x > 14) as usize])));
    assert!(gpu.broken().is_none());
}

/// Shown larger or smaller: every pixel of the window is the average of what it covers, reckoned here once more.
#[test]
fn any_size_of_window() {
    let mut gpu = match Gpu::new(Api::OpenGl, true) {
        Ok(g) => g,
        Err(e) if e == "no graphics chip" => return eprintln!("not tested: {e}"),
        Err(e) => panic!("{e}"),
    };
    let (w, h) = (40usize, 30usize);
    // Thin bright lines, as in floor tiles.
    let sheet = Pixels::new((0..w * h).map(|i| if i % w % 3 == 0 || i / w % 5 == 2 { [250, 180, 90, 255] } else { [20, 30, 40, 255] }).collect());
    let steps = [Step { px: &sheet, stride: w, size: (w as i32, h as i32), at: (0, 0), mode: 0, key: sheet.key(0) }];
    for (tw, th) in [(52usize, 39usize), (77, 58), (39, 29), (30, 22), (21, 16)] {
        gpu.shown = Some((tw as u32, th as u32));
        let px = gpu.draw(w as u32, h as u32, &[Plane { steps: &steps, apart: None, shadow: None, masks: vec![], hidden: false }]).unwrap();
        assert_eq!(px.len(), tw * th * 4);
        let part = |n: usize, from: usize, to: usize, i: usize| {
            let one = from as f32 / to as f32;
            ((i as f32 + 1.0) * one).min(n as f32 + 1.0) - (i as f32 * one).max(n as f32)
        };
        for (x, y) in (0..tw).flat_map(|x| (0..th).map(move |y| (x, y))) {
            let (mut sum, mut all) = ([0.0f32; 3], 0.0);
            for (sx, sy) in (0..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
                let (a, b) = (part(sx, w, tw, x), part(sy, h, th, y));
                if a > 0.0 && b > 0.0 {
                    (0..3).for_each(|c| sum[c] += sheet[sy * w + sx][c] as f32 * a * b);
                    all += a * b;
                }
            }
            let got = &px[(y * tw + x) * 4..][..3];
            assert!((0..3).all(|c| (got[c] as f32 - sum[c] / all).abs() < 2.0), "{tw}x{th} at {x},{y}: {got:?}, not {:?}", sum.map(|s| s / all));
        }
    }
}

/// As fast as it goes, so that telling the chip and fetching from it overlap in every way: no picture may get lost, and it stays usable.
#[test]
fn none_is_lost() {
    let mut gpu = match Gpu::new(Api::OpenGl, true) {
        Ok(g) => g,
        Err(e) if e == "no graphics chip" => return eprintln!("not tested: {e}"),
        Err(e) => panic!("{e}"),
    };
    let steps = [Step { px: &[[9, 8, 7, 255]], stride: 0, size: (16, 16), at: (0, 0), mode: 0, key: None }];
    let (mut begun, mut back) = (0, 0);
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 8 {
        if !gpu.busy() {
            gpu.begin(16, 16, &[Plane { steps: &steps, apart: None, shadow: None, masks: vec![], hidden: false }]).unwrap();
            begun += 1;
        }
        back += gpu.finished(false).is_some() as u32;
    }
    while gpu.finished(true).is_some() {
        back += 1;
    }
    println!("{begun} pictures, {back} came back");
    assert_eq!((back, gpu.broken()), (begun, None));
}
