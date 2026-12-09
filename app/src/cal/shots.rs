//! `rosie --sim`: PNGs of the Calibre screens (no network; the lists are made up).
use super::*;
use rosie_calibre::Group;

fn book(id: u64, title: &str, author: &str, series: Option<(&str, f64)>, tags: &[&str]) -> RemoteBook {
    RemoteBook {
        id,
        title: title.into(),
        authors: vec![author.into()],
        series: series.map(|s| s.0.into()),
        series_index: series.map(|s| s.1),
        tags: tags.iter().map(|s| s.to_string()).collect(),
        formats: vec!["EPUB".into(), "PDF".into()],
        comments: "A tall ship leaves harbour at dusk. What the crew finds on the far shore changes how they think about home, and about each other.".into(),
        languages: vec!["en".into()],
        raw: Default::default(),
    }
}

pub fn run(app: &mut App, p: &mut Platform, state: &SimHandle, out: &Path) -> io::Result<()> {
    let shot = |app: &mut App, p: &mut Platform, name: &str, change: Change| -> io::Result<()> {
        app.redraw(p, change)?;
        let path = out.join(format!("{name}.png"));
        state.borrow().save_png(&path)?;
        println!("{}", path.display());
        Ok(())
    };
    app.wifi_on = true;
    app.prefs.set("calibre.name", "Rosie");
    app.prefs.set("calibre.server", "192.168.1.20:8080");

    // Wireless: waiting, connected, receiving.
    app.show(Screen::Cal(Page::Main));
    app.cal.wl.phase = Phase::Waiting;
    shot(app, p, "cal-waiting", Change::Screen)?;
    app.cal.wl.phase = Phase::Connected;
    app.cal.wl.host = "192.168.1.20".into();
    app.cal.wl.library = "Calibre Library".into();
    app.cal.wl.received = 2;
    shot(app, p, "cal-connected", Change::Content)?;
    app.cal.wl.receiving = Some(("The Left Hand of Darkness".into(), 3, 7));
    shot(app, p, "cal-receiving", Change::Content)?;
    app.cal.wl = reset(app.cal.wl.tx.clone(), std::mem::replace(&mut app.cal.wl.rx, channel().1));
    app.show(Screen::Cal(Page::Options));
    app.prefs.set("calibre.read_col", "#read");
    shot(app, p, "cal-options", Change::Screen)?;
    app.show(Screen::Cal(Page::Edit(Field::Password)));
    shot(app, p, "cal-edit", Change::Screen)?;

    // Content server with made-up answers.
    app.show(Screen::Cal(Page::Server));
    shot(app, p, "cal-server", Change::Screen)?;
    let items = vec![
        book(1, "The Dispossessed", "Ursula K. Le Guin", Some(("Hainish Cycle", 5.0)), &["Science fiction"]),
        book(2, "A Wizard of Earthsea", "Ursula K. Le Guin", Some(("Earthsea Cycle", 1.0)), &["Fantasy"]),
        book(3, "Dune", "Frank Herbert", Some(("Dune", 1.0)), &["Science fiction", "Classic"]),
        book(4, "The Time Machine", "H. G. Wells", None, &["Classic"]),
        book(5, "Piranesi", "Susanna Clarke", None, &["Fantasy"]),
        book(6, "Leviathan Wakes", "James S. A. Corey", Some(("The Expanse", 1.0)), &["Science fiction"]),
    ];
    let src = Src { title: "Newest".into(), query: String::new(), order: Order::Newest };
    {
        let s = &mut app.cal.srv;
        s.lib = Some("main".into());
        s.libs = vec![LibraryInfo { id: "main".into(), name: "Calibre Library".into() }, LibraryInfo { id: "kids".into(), name: "Kids".into() }];
        for b in &items {
            s.known.insert(b.id, b.clone());
            s.asked.insert(b.id);
        }
        s.books_src = Some(src.clone());
        s.books = Load::Done(Books { src: src.clone(), items, total: 312 });
    }
    app.show(Screen::Cal(Page::Books(src)));
    shot(app, p, "cal-server-books", Change::Screen)?;
    app.show(Screen::Cal(Page::Detail(3)));
    shot(app, p, "cal-server-book", Change::Screen)?;
    app.cal.srv.dl = Some((3, 412_000, 1_030_000));
    shot(app, p, "cal-server-download", Change::Content)?;
    app.cal.srv.dl = None;
    app.cal.srv.groups_cat = Some(Category::Authors);
    app.cal.srv.groups = Load::Done(
        [("Frank Herbert", 6), ("H. G. Wells", 4), ("James S. A. Corey", 9), ("Susanna Clarke", 2), ("Ursula K. Le Guin", 14)]
            .iter()
            .map(|(n, c)| Group { name: n.to_string(), count: *c })
            .collect(),
    );
    app.show(Screen::Cal(Page::Groups(Category::Authors)));
    shot(app, p, "cal-server-authors", Change::Screen)?;
    app.cal.srv.books = Load::Idle;
    app.cal.srv.books_src = None;
    app.cal.srv.known.clear();
    app.cal.srv.lib = None;
    app.cal.srv.libs.clear();
    app.cal.srv.groups = Load::Idle;
    app.cal.srv.asked.clear();
    app.wifi_on = false;
    Ok(())
}

fn reset(tx: Sender<WMsg>, rx: Receiver<WMsg>) -> Wireless {
    Wireless {
        phase: Phase::Idle,
        host: String::new(),
        library: String::new(),
        receiving: None,
        received: 0,
        removed: 0,
        error: None,
        note: None,
        user_stopped: false,
        last_try: None,
        stop: Arc::new(AtomicBool::new(false)),
        tx,
        rx,
        running: false,
        paused: false,
        ids: HashMap::new(),
        before: HashMap::new(),
    }
}
