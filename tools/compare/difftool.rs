
use std::env;
use std::fs;

struct Img { w: usize, h: usize, px: Vec<[u8;3]> }

fn read_bmp(path: &str) -> Img {
    let d = fs::read(path).expect("read");
    let off = u32::from_le_bytes([d[10],d[11],d[12],d[13]]) as usize;
    let w = i32::from_le_bytes([d[18],d[19],d[20],d[21]]) as usize;
    let hraw = i32::from_le_bytes([d[22],d[23],d[24],d[25]]);
    let bpp = u16::from_le_bytes([d[28],d[29]]) as usize;
    let top_down = hraw < 0;
    let h = hraw.unsigned_abs() as usize;
    let bypp = bpp / 8;
    let stride = (w * bypp + 3) & !3;
    let mut px = vec![[0u8;3]; w*h];
    for y in 0..h {
        let row = if top_down { y } else { h - 1 - y };
        let base = off + row * stride;
        for x in 0..w {
            let i = base + x * bypp;
            px[y*w + x] = [d[i+2], d[i+1], d[i]];
        }
    }
    Img { w, h, px }
}

fn write_bmp(path: &str, w: usize, h: usize, px: &Vec<[u8;3]>) {
    let stride = (w*3 + 3) & !3;
    let size = 54 + stride*h;
    let mut out = vec![0u8; size];
    out[0] = b'B'; out[1] = b'M';
    out[2..6].copy_from_slice(&(size as u32).to_le_bytes());
    out[10..14].copy_from_slice(&54u32.to_le_bytes());
    out[14..18].copy_from_slice(&40u32.to_le_bytes());
    out[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    out[22..26].copy_from_slice(&(h as i32).to_le_bytes());
    out[26..28].copy_from_slice(&1u16.to_le_bytes());
    out[28..30].copy_from_slice(&24u16.to_le_bytes());
    out[34..38].copy_from_slice(&((stride*h) as u32).to_le_bytes());
    for y in 0..h {
        let row = h - 1 - y;
        let base = 54 + row*stride;
        for x in 0..w {
            let p = px[y*w+x];
            out[base + x*3] = p[2];
            out[base + x*3 + 1] = p[1];
            out[base + x*3 + 2] = p[0];
        }
    }
    fs::write(path, out).expect("write");
}

fn flatdiff(a: &Img, b: &Img, out: &str, thresh: i32, block: usize, flatmax: i32) {
    let w = a.w.min(b.w); let h = a.h.min(b.h);
    let rng = |im: &Img, x0: usize, y0: usize, x1: usize, y1: usize| -> i32 {
        let mut lo = [255i32;3]; let mut hi = [0i32;3];
        for y in y0..y1 { for x in x0..x1 {
            let p = im.px[y*im.w+x];
            for c in 0..3 { let v = p[c] as i32; if v < lo[c] { lo[c] = v; } if v > hi[c] { hi[c] = v; } }
        } }
        (hi[0]-lo[0]).max(hi[1]-lo[1]).max(hi[2]-lo[2])
    };
    let bx = (w+block-1)/block; let by = (h+block-1)/block;
    let mut cnt = vec![0u32; bx*by]; let mut mxd = vec![0i32; bx*by];
    let mut rowc = vec![0u32; h]; let mut colc = vec![0u32; w];
    let mut total: u64 = 0; let mut flat: u64 = 0; let mut dsum: u64 = 0;
    let mut img = vec![[0u8;3]; w*h];
    for y in 0..h { for x in 0..w {
        let x0 = x.saturating_sub(1); let x1 = (x+2).min(w);
        let y0 = y.saturating_sub(1); let y1 = (y+2).min(h);
        let ra = rng(a, x0, y0, x1, y1);
        let rb = rng(b, x0, y0, x1, y1);
        let p = a.px[y*a.w+x]; let q = b.px[y*b.w+x];
        let lum = (p[0] as u32*30 + p[1] as u32*59 + p[2] as u32*11)/100;
        let d2 = (lum*45/100) as u8;
        if ra <= flatmax && rb <= flatmax {
            flat += 1;
            let d = (p[0] as i32-q[0] as i32).abs().max((p[1] as i32-q[1] as i32).abs()).max((p[2] as i32-q[2] as i32).abs());
            let k = (y/block)*bx + x/block;
            if d > mxd[k] { mxd[k] = d; }
            if d > thresh {
                cnt[k] += 1; total += 1; dsum += d as u64; rowc[y] += 1; colc[x] += 1;
                img[y*w+x] = [255,0,255];
            } else { img[y*w+x] = [d2,d2,d2]; }
        } else {
            img[y*w+x] = [d2/2+40, d2/2+40, d2/2+10];
        }
    } }
    write_bmp(out, w, h, &img);
    println!("flat {} ({:.1}%) flat-differing {} ({:.3}% of flat) mean delta {:.1}",
        flat, 100.0*flat as f64/(w*h) as f64, total, 100.0*total as f64/flat as f64,
        if total>0 { dsum as f64/total as f64 } else { 0.0 });
    let mut idx: Vec<usize> = (0..cnt.len()).filter(|&i| cnt[i]>0).collect();
    idx.sort_by(|&p,&q| cnt[q].cmp(&cnt[p]));
    for &i in idx.iter().take(40) {
        let bxx = i%bx; let byy = i/bx;
        let px0 = bxx*block; let py0 = byy*block;
        println!("  px {},{}-{},{} pts {},{}-{},{} n={} maxd={}",
            px0,py0,px0+block,py0+block, px0/2,py0/2,(px0+block)/2,(py0+block)/2, cnt[i], mxd[i]);
    }
    println!("-- row bands 8 (count>80) --");
    let mut y = 0;
    while y < h {
        let mut c = 0u32;
        for yy in y..(y+8).min(h) { c += rowc[yy]; }
        if c > 80 { println!("  y {}-{} {}", y, y+7, c); }
        y += 8;
    }
    println!("-- col bands 8 (count>80) --");
    let mut x = 0;
    while x < w {
        let mut c = 0u32;
        for xx in x..(x+8).min(w) { c += colc[xx]; }
        if c > 80 { println!("  x {}-{} {}", x, x+7, c); }
        x += 8;
    }
}

fn inkbox(im: &Img, x0: usize, y0: usize, x1: usize, y1: usize, th: i32) -> Option<(usize,usize,usize,usize,u64)> {
    let mut mnx = usize::MAX; let mut mny = usize::MAX; let mut mxx = 0usize; let mut mxy = 0usize; let mut n = 0u64;
    for y in y0..y1.min(im.h) { for x in x0..x1.min(im.w) {
        let p = im.px[y*im.w+x];
        if (p[0] as i32 + p[1] as i32 + p[2] as i32) > th*3 {
            if x < mnx { mnx = x; } if x > mxx { mxx = x; }
            if y < mny { mny = y; } if y > mxy { mxy = y; }
            n += 1;
        }
    } }
    if n == 0 { None } else { Some((mnx, mny, mxx, mxy, n)) }
}

fn resize_nn(im: &Img, w: usize, h: usize) -> Img {
    let mut px = vec![[0u8;3]; w*h];
    for y in 0..h {
        let sy = (y * im.h) / h;
        for x in 0..w {
            let sx = (x * im.w) / w;
            px[y*w+x] = im.px[sy*im.w+sx];
        }
    }
    Img { w, h, px }
}

/// The overlap picture: Explorer's own pixels, with every pixel that differs painted red.
fn redoverlay(a: &Img, b: &Img, out: &str, thresh: i32, block: usize, flatmax: i32) {
    let w = a.w.min(b.w); let h = a.h.min(b.h);
    let rng = |im: &Img, x0: usize, y0: usize, x1: usize, y1: usize| -> i32 {
        let mut lo = [255i32;3]; let mut hi = [0i32;3];
        for y in y0..y1 { for x in x0..x1 {
            let p = im.px[y*im.w+x];
            for c in 0..3 { let v = p[c] as i32; if v < lo[c] { lo[c] = v; } if v > hi[c] { hi[c] = v; } }
        } }
        (hi[0]-lo[0]).max(hi[1]-lo[1]).max(hi[2]-lo[2])
    };
    let mut img = vec![[0u8;3]; w*h];
    let mut total: u64 = 0; let mut flat: u64 = 0;
    let mut rowc = vec![0u32; h];
    let (bx, by) = ((w+block-1)/block, (h+block-1)/block);
    let mut cnt = vec![0u32; bx*by];
    for y in 0..h { for x in 0..w {
        let p = a.px[y*a.w+x]; let q = b.px[y*b.w+x];
        let x0 = x.saturating_sub(1); let x1 = (x+2).min(w);
        let y0 = y.saturating_sub(1); let y1 = (y+2).min(h);
        let ra = rng(a, x0, y0, x1, y1);
        let rb = rng(b, x0, y0, x1, y1);
        img[y*w+x] = p;
        if ra <= flatmax && rb <= flatmax {
            flat += 1;
            let d = (p[0] as i32-q[0] as i32).abs().max((p[1] as i32-q[1] as i32).abs()).max((p[2] as i32-q[2] as i32).abs());
            if d > thresh {
                total += 1; rowc[y] += 1; cnt[(y/block)*bx + x/block] += 1;
                img[y*w+x] = [255,0,0];
            }
        }
    } }
    write_bmp(out, w, h, &img);
    println!("{}x{} overlap, flat {} differing {} ({:.4}% of flat)", w, h, flat, total,
        100.0*total as f64/flat.max(1) as f64);
    let mut idx: Vec<usize> = (0..cnt.len()).filter(|&i| cnt[i]>0).collect();
    idx.sort_by(|&p,&q| cnt[q].cmp(&cnt[p]));
    for &i in idx.iter().take(20) {
        let (bxx, byy) = (i%bx, i/bx);
        println!("  at {},{} n={} (logical {},{})", bxx*block, byy*block, cnt[i],
            (bxx*block)/2, (byy*block)/2);
    }
    let mut y = 0;
    while y < h {
        let mut c = 0u32;
        for yy in y..(y+8).min(h) { c += rowc[yy]; }
        if c > 40 { println!("  band y {}-{} n={}", y, y+7, c); }
        y += 8;
    }
}

/// Every pixel is compared; a pixel whose any channel differs by more than the threshold
/// is painted red. The block size only groups the report of where differences cluster.
fn strict(a: &Img, b: &Img, out: &str, thresh: i32, block: usize) {
    let w = a.w.min(b.w); let h = a.h.min(b.h);
    let (bx, by) = ((w+block-1)/block, (h+block-1)/block);
    let mut cnt = vec![0u32; bx*by];
    let mut rowc = vec![0u32; h];
    let mut img = vec![[0u8;3]; w*h];
    let mut total: u64 = 0;
    let mut dsum: u64 = 0;
    for y in 0..h { for x in 0..w {
        let p = a.px[y*a.w+x]; let q = b.px[y*b.w+x];
        let d = (p[0] as i32-q[0] as i32).abs()
            .max((p[1] as i32-q[1] as i32).abs())
            .max((p[2] as i32-q[2] as i32).abs());
        let lum = (p[0] as u32*30 + p[1] as u32*59 + p[2] as u32*11)/100;
        let d2 = (lum*45/100) as u8;
        img[y*w+x] = [d2, d2, d2];
        if d > thresh {
            total += 1; dsum += d as u64;
            rowc[y] += 1;
            cnt[(y/block)*bx + x/block] += 1;
            img[y*w+x] = [255,0,0];
        }
    } }
    write_bmp(out, w, h, &img);
    println!("{}x{} strict: {} of {} pixels differ ({:.4}%), mean delta {:.1}",
        w, h, total, w*h, 100.0*total as f64/(w*h) as f64,
        if total>0 { dsum as f64/total as f64 } else { 0.0 });
    let mut idx: Vec<usize> = (0..cnt.len()).filter(|&i| cnt[i]>0).collect();
    idx.sort_by(|&p,&q| cnt[q].cmp(&cnt[p]));
    for &i in idx.iter().take(30) {
        let (bxx, byy) = (i%bx, i/bx);
        println!("  at {},{} n={} (logical {},{})", bxx*block, byy*block, cnt[i],
            (bxx*block)/2, (byy*block)/2);
    }
    println!("-- row bands 8 --");
    let mut y = 0;
    while y < h {
        let mut c = 0u32;
        for yy in y..(y+8).min(h) { c += rowc[yy]; }
        if c > 200 { println!("  y {}-{} n={}", y, y+7, c); }
        y += 8;
    }
}

fn main() {
    let a: Vec<String> = env::args().collect();
    match a[1].as_str() {
        "scale" => {
            let x = read_bmp(&a[2]);
            let (w, h): (usize, usize) = (a[4].parse().unwrap(), a[5].parse().unwrap());
            let y = resize_nn(&x, w, h);
            write_bmp(&a[3], w, h, &y.px);
            println!("scaled {}x{} to {}x{}", x.w, x.h, w, h);
        }
        // Strict overlap: every pixel counts, and a single channel differing by more than
        // the threshold paints it red. No flat-neighbourhood filter.
        "strict" => {
            let x = read_bmp(&a[2]); let y = read_bmp(&a[3]);
            strict(&x, &y, &a[4], a[5].parse().unwrap(), a[6].parse().unwrap());
        }
        "redoverlay" => {
            let x = read_bmp(&a[2]); let y = read_bmp(&a[3]);
            redoverlay(&x, &y, &a[4], a[5].parse().unwrap(), a[6].parse().unwrap(), a[7].parse().unwrap());
        }
        "flatdiff" => {
            let x = read_bmp(&a[2]); let y = read_bmp(&a[3]);
            flatdiff(&x, &y, &a[4], a[5].parse().unwrap(), a[6].parse().unwrap(), a[7].parse().unwrap());
        }
        "ink" => {
            let x = read_bmp(&a[2]); let y = read_bmp(&a[3]);
            let n: Vec<usize> = a[4..8].iter().map(|s| s.parse().unwrap()).collect();
            let th: i32 = a[8].parse().unwrap();
            let e = inkbox(&x, n[0], n[1], n[2], n[3], th);
            let f = inkbox(&y, n[0], n[1], n[2], n[3], th);
            println!("rect {}..{} {}..{} thresh {}", n[0], n[2], n[1], n[3], th);
            match e { Some((x0,y0,x1,y1,c)) => println!("  ex {}..{} {}..{} n={}", x0,x1,y0,y1,c), None => println!("  ex empty") }
            match f { Some((x0,y0,x1,y1,c)) => println!("  wf {}..{} {}..{} n={}", x0,x1,y0,y1,c), None => println!("  wf empty") }
            if let (Some(e), Some(f)) = (e, f) {
                println!("  delta x{:+} y{:+} w{:+} h{:+} ink{:+}", f.0 as i64 - e.0 as i64, f.1 as i64 - e.1 as i64, (f.2-f.0) as i64 - (e.2-e.0) as i64, (f.3-f.1) as i64 - (e.3-e.1) as i64, f.4 as i64 - e.4 as i64);
            }
        }
        "row" => {
            let img = read_bmp(&a[2]);
            let y: usize = a[3].parse().unwrap();
            let x0: usize = a[4].parse().unwrap();
            let x1: usize = a[5].parse().unwrap();
            let mut prev: Option<[u8;3]> = None;
            let mut out = String::new();
            for x in x0..x1.min(img.w) {
                let p = img.px[y*img.w+x];
                if prev != Some(p) { out.push_str(&format!(" {}={:02X}{:02X}{:02X}", x, p[0], p[1], p[2])); prev = Some(p); }
            }
            println!("row {}:{}", y, out);
        }
        "col" => {
            let img = read_bmp(&a[2]);
            let x: usize = a[3].parse().unwrap();
            let y0: usize = a[4].parse().unwrap();
            let y1: usize = a[5].parse().unwrap();
            let mut prev: Option<[u8;3]> = None;
            let mut out = String::new();
            for y in y0..y1.min(img.h) {
                let p = img.px[y*img.w+x];
                if prev != Some(p) { out.push_str(&format!(" {}={:02X}{:02X}{:02X}", y, p[0], p[1], p[2])); prev = Some(p); }
            }
            println!("col {}:{}", x, out);
        }
        "profh" => {
            let img = read_bmp(&a[2]);
            let x0: usize = a[3].parse().unwrap();
            let x1: usize = a[4].parse().unwrap();
            let y0: usize = a[5].parse().unwrap();
            let y1: usize = a[6].parse().unwrap();
            let th: i32 = a[7].parse().unwrap();
            let mut run: Option<(usize, u32)> = None;
            for y in y0..y1.min(img.h) {
                let mut c = 0u32;
                for x in x0..x1.min(img.w) {
                    let p = img.px[y*img.w+x];
                    if (p[0] as i32 + p[1] as i32 + p[2] as i32) > th*3 { c += 1; }
                }
                if c > 0 {
                    match run { Some((s, m)) => { run = Some((s, m.max(c))); } None => { run = Some((y, c)); } }
                } else if let Some((s, m)) = run.take() { println!("  {}..{} ({} rows, max {})", s, y-1, y-s, m); }
            }
            if let Some((s, m)) = run { println!("  {}..{} ({} rows, max {})", s, y1-1, y1-s, m); }
        }
        "profw" => {
            let img = read_bmp(&a[2]);
            let x0: usize = a[3].parse().unwrap();
            let x1: usize = a[4].parse().unwrap();
            let y0: usize = a[5].parse().unwrap();
            let y1: usize = a[6].parse().unwrap();
            let th: i32 = a[7].parse().unwrap();
            let mut run: Option<(usize, u32)> = None;
            for x in x0..x1.min(img.w) {
                let mut c = 0u32;
                for y in y0..y1.min(img.h) {
                    let p = img.px[y*img.w+x];
                    if (p[0] as i32 + p[1] as i32 + p[2] as i32) > th*3 { c += 1; }
                }
                if c > 0 {
                    match run { Some((s, m)) => { run = Some((s, m.max(c))); } None => { run = Some((x, c)); } }
                } else if let Some((s, m)) = run.take() { println!("  {}..{} ({} cols, max {})", s, x-1, x-s, m); }
            }
            if let Some((s, m)) = run { println!("  {}..{} ({} cols, max {})", s, x1-1, x1-s, m); }
        }
        _ => println!("modes: flatdiff ink row col profh profw"),
    }
}
