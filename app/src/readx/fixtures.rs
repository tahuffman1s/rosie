//! A PDF and a dictionary for the sim pictures and the tests, and the pictures themselves.
use super::*;
use rosie_library::BookId;

/// A Letter-size PDF of `pages` pages: a heading and two columns of text each. Plain
/// Helvetica, so MuPDF needs no font file.
pub fn pdf_bytes(pages: usize) -> Vec<u8> {
    let text = "The quiet reader walked slowly past the old cats and boxes while the light faded over the page. \
                Running water filled the stone basin and the children laughed at the walking birds. ";
    let wrap = |s: &str, n: usize| -> Vec<String> {
        let mut lines = vec![];
        let mut cur = String::new();
        for w in s.split_whitespace() {
            if cur.len() + w.len() + 1 > n && !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur += w;
        }
        lines.push(cur);
        lines
    };
    let mut objs: Vec<String> = vec![String::new(); 3 + 2 * pages];
    objs[0] = "<< /Type /Catalog /Pages 2 0 R >>".into();
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    objs[1] = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages);
    objs[2] = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into();
    for p in 0..pages {
        let mut c = String::new();
        c += &format!("BT /F1 18 Tf 72 720 Td (Chapter {}: A quiet page) Tj ET\n", p + 1);
        let body = text.repeat(12);
        let lines = wrap(&body, 36);
        for col in 0..2 {
            let x = 72 + col * 240;
            for (i, l) in lines.iter().skip(col * 40).take(40).enumerate() {
                c += &format!("BT /F1 11 Tf {x} {} Td ({l}) Tj ET\n", 680 - i as i32 * 15);
            }
        }
        c += &format!("BT /F1 9 Tf 300 40 Td ({}) Tj ET\n", p + 1);
        objs[3 + 2 * p] = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", 5 + 2 * p);
        objs[4 + 2 * p] = format!("<< /Length {} >>\nstream\n{}endstream", c.len(), c);
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = vec![];
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

/// Writes a tiny StarDict dictionary `name` with `entries` (sorted by the caller is not
/// needed) below `<dir>/dictionaries/`; the `.ifo` path.
pub fn write_dict(dir: &Path, name: &str, entries: &[(&str, &str)]) -> io::Result<PathBuf> {
    let d = dir.join("dictionaries").join(name);
    std::fs::create_dir_all(&d)?;
    let mut e: Vec<(&str, &str)> = entries.to_vec();
    e.sort_by_key(|(w, _)| w.to_lowercase());
    let (mut idx, mut dict) = (Vec::new(), Vec::new());
    for (w, t) in &e {
        idx.extend_from_slice(w.as_bytes());
        idx.push(0);
        idx.extend_from_slice(&(dict.len() as u32).to_be_bytes());
        idx.extend_from_slice(&(t.len() as u32).to_be_bytes());
        dict.extend_from_slice(t.as_bytes());
    }
    let ifo = d.join(format!("{name}.ifo"));
    std::fs::write(&ifo, format!("StarDict's dict ifo file\nversion=2.4.2\nbookname=Tiny English {name}\nwordcount={}\nidxfilesize={}\nsametypesequence=m\n", e.len(), idx.len()))?;
    std::fs::write(d.join(format!("{name}.idx")), idx)?;
    std::fs::write(d.join(format!("{name}.dict")), dict)?;
    Ok(ifo)
}

fn shot(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path, name: &str, change: Change) -> io::Result<()> {
    app.redraw(p, change)?;
    let path = out.join(format!("readx-{name}.png"));
    state.borrow().save_png(&path)?;
    println!("{}", path.display());
    Ok(())
}

fn upd(app: &mut App, p: &mut Platform, m: Msg) -> io::Result<()> {
    update(app, p, m).map(|_| ())
}

/// The middle word of the shown page, with a point inside it.
pub fn some_word(app: &App) -> Option<(String, i32, i32)> {
    let (w, h) = app.size();
    let r = app.reader.as_ref()?;
    let words = r.doc()?.words(r.page, w, h).ok()?;
    let long: Vec<_> = words.iter().filter(|x| x.text.chars().filter(|c| c.is_alphabetic()).count() >= 5).collect();
    let word = long.get(long.len() / 2)?;
    let (x, y, ww, hh) = word.rect;
    Some((word.text.clone(), x + ww as i32 / 2, y + hh as i32 / 2))
}

pub fn sim_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    let books = p.system.paths().books.clone();
    let pdf_dir = books.join("Fixtures");
    std::fs::create_dir_all(&pdf_dir)?;
    std::fs::write(pdf_dir.join("Sample Paper.pdf"), pdf_bytes(4))?;
    let _ = app.lib.scan();
    app.changed();
    let Some(reading) = app.current().map(|b| b.id) else { return Ok(()) };
    let pdf = crate::mock::id_by_title(&app.lib, "Sample Paper");
    app.show(Screen::Reader(reading));
    let _ = app.redraw(p, Change::Screen);
    if let Some((word, x, y)) = some_word(app) {
        let key = word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        write_dict(&books, "tiny", &[(&key, "A word picked for the picture. It stands for whatever the reader's hand rests on; this card shows how a definition is laid out, how long entries are paged, and where the buttons sit."), ("quiet", "making little noise")])?;
        app.readx.scan_dicts();
        upd(app, p, Msg::PageHold(x, y))?;
        shot(app, p, state, out, "dictionary", Change::Content)?;
        upd(app, p, Msg::Highlight)?;
        shot(app, p, state, out, "highlight", Change::Content)?;
        upd(app, p, Msg::ToggleBookmark)?;
    }
    upd(app, p, Msg::ZoneAction(Zone::Top))?;
    upd(app, p, Msg::ZoneAction(Zone::Top))?;
    upd(app, p, Msg::ZonesReset)?;
    if let Some(r) = &mut app.reader {
        r.menu = true;
    }
    shot(app, p, state, out, "menu", Change::Content)?;
    upd(app, p, Msg::Open(Page::Annots))?;
    shot(app, p, state, out, "annots", Change::Screen)?;
    upd(app, p, Msg::Tab(Tab::Highlights))?;
    upd(app, p, Msg::Export)?;
    shot(app, p, state, out, "annots-highlights", Change::Content)?;
    app.update(AppMsg::Back);
    upd(app, p, Msg::Open(Page::GoTo))?;
    upd(app, p, Msg::GoDigit(4))?;
    upd(app, p, Msg::GoDigit(2))?;
    shot(app, p, state, out, "goto", Change::Screen)?;
    app.update(AppMsg::Back);
    // Statistics: a week of reading.
    let today = stats::day_of(app.now, app.readx.utc_off);
    for (k, mins) in [12u64, 40, 0, 25, 55, 31, 18].into_iter().enumerate() {
        app.readx.stats.add(today - 6 + k as i64, "demo", "Dune", mins * 60, mins / 2);
    }
    upd(app, p, Msg::Open(Page::Stats))?;
    shot(app, p, state, out, "stats", Change::Screen)?;
    app.update(AppMsg::Back);
    upd(app, p, Msg::Open(Page::View))?;
    shot(app, p, state, out, "view-reflowable", Change::Screen)?;
    app.update(AppMsg::Back);
    app.show(Screen::Root(crate::app::Tab::Settings));
    upd(app, p, Msg::Open(Page::Zones))?;
    shot(app, p, state, out, "zones", Change::Screen)?;
    upd(app, p, Msg::ZoneAction(Zone::Bottom))?;
    upd(app, p, Msg::ZoneStep(Zone::Bottom, 1))?;
    shot(app, p, state, out, "zones-bottom", Change::Content)?;
    upd(app, p, Msg::ZonesReset)?;
    app.show(Screen::Root(crate::app::Tab::Settings));
    upd(app, p, Msg::Open(Page::Dict))?;
    shot(app, p, state, out, "dict", Change::Screen)?;
    // A PDF: plain, zoomed, cropped, two columns.
    if let Some(id) = pdf {
        pdf_shots(app, p, state, out, id)?;
    }
    Ok(())
}

fn pdf_shots(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path, id: BookId) -> io::Result<()> {
    app.show(Screen::Reader(id));
    shot(app, p, state, out, "pdf-plain", Change::Screen)?;
    if let Some(r) = &mut app.reader {
        r.menu = true;
    }
    shot(app, p, state, out, "pdf-menu", Change::Content)?;
    upd(app, p, Msg::Open(Page::View))?;
    upd(app, p, Msg::View(ViewMsg::CropMode(1)))?;
    shot(app, p, state, out, "pdf-view-menu", Change::Screen)?;
    app.update(AppMsg::Back);
    if let Some(r) = &mut app.reader {
        r.menu = false;
    }
    shot(app, p, state, out, "pdf-cropped", Change::Screen)?;
    upd(app, p, Msg::View(ViewMsg::Zoom(2)))?;
    shot(app, p, state, out, "pdf-zoomed", Change::Screen)?;
    upd(app, p, Msg::View(ViewMsg::Reset))?;
    upd(app, p, Msg::View(ViewMsg::CropMode(1)))?;
    upd(app, p, Msg::View(ViewMsg::Columns(2)))?;
    shot(app, p, state, out, "pdf-two-columns", Change::Screen)?;
    upd(app, p, Msg::View(ViewMsg::Reset))?;
    Ok(())
}
