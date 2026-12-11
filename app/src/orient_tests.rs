use super::*;
use crate::mock;
use rosie_platform::sim::{self, SimHandle};
use rosie_platform::{Accel, Event, TouchPhase};
use std::thread::ThreadId;

// ---------------------------------------------------------------- synthetic traces

/// Tiny deterministic noise in -1..1.
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }
}

/// Held in the reading posture (screen tilted back: 0.3 g out of the screen), the "up"
/// reading `deg` degrees from +y towards +x (screen frame, m/s^2).
fn held(deg: f32) -> [f32; 3] {
    let a = deg.to_radians();
    [0.954 * G * a.sin(), 0.954 * G * a.cos(), 0.3 * G]
}

const FLAT_UP: [f32; 3] = [0.02 * G, 0.03 * G, G];
const FLAT_DOWN: [f32; 3] = [0.02 * G, -0.03 * G, -G];

/// Feeds `(t_ms, reading)` and returns the sequence of distinct stable rotations that appeared
/// (starting from the one the UI shows, `base`).
fn run(det: &mut Detector, base: Rotation, trace: &[(u64, [f32; 3])]) -> Vec<Rotation> {
    let mut seen = vec![base];
    for &(t, v) in trace {
        det.feed(t, v);
        if let Some(s) = det.stable() {
            if *seen.last().unwrap() != s {
                seen.push(s);
            }
        }
    }
    seen
}

fn hold(from: u64, ms: u64, step: u64, mut f: impl FnMut(u64) -> [f32; 3]) -> Vec<(u64, [f32; 3])> {
    (0..ms / step).map(|i| (from + i * step, f(from + i * step))).collect()
}

#[test]
fn classify_sectors_and_no_opinion() {
    assert_eq!(classify(held(0.0)), Verdict::Sector(Rotation::R0));
    assert_eq!(classify(held(29.0)), Verdict::Sector(Rotation::R0));
    assert_eq!(classify(held(45.0)), Verdict::Between);
    assert_eq!(classify(held(61.0)), Verdict::Sector(Rotation::R90));
    assert_eq!(classify(held(180.0)), Verdict::Sector(Rotation::R180));
    assert_eq!(classify(held(-90.0)), Verdict::Sector(Rotation::R270));
    assert_eq!(classify(held(-29.0)), Verdict::Sector(Rotation::R0));
    assert_eq!(classify(held(-45.0)), Verdict::Between);
    assert_eq!(classify(FLAT_UP), Verdict::Flat);
    assert_eq!(classify(FLAT_DOWN), Verdict::Flat);
    // 29 degrees from flat: in-plane 0.48 g.
    assert_eq!(classify([0.0, 0.48 * G, 0.877 * G]), Verdict::Flat);
    assert_eq!(classify([0.0, 2.0 * G, 0.0]), Verdict::Shaking);
    assert_eq!(classify([0.0, 0.5 * G, 0.0]), Verdict::Shaking);
}

#[test]
fn flat_on_a_table_never_rotates() {
    for flat in [FLAT_UP, FLAT_DOWN] {
        let mut d = Detector::new(SETTLE_MS);
        let mut rng = Rng(1);
        let tr = hold(0, 60_000, 1000, |_| [flat[0] + 0.01 * rng.next() * G, flat[1] + 0.01 * rng.next() * G, flat[2]]);
        assert_eq!(run(&mut d, Rotation::R0, &tr), vec![Rotation::R0]);
        assert_eq!(d.stable(), None);
    }
}

#[test]
fn held_in_hand_with_tremor_stays_portrait() {
    let mut d = Detector::new(SETTLE_MS);
    let mut rng = Rng(7);
    let tr = hold(0, 60_000, 250, |t| {
        let wobble = 10.0 * (t as f32 / 700.0).sin();
        let v = held(wobble);
        [v[0] + 0.1 * G * rng.next(), v[1] + 0.1 * G * rng.next(), v[2] + 0.1 * G * rng.next()]
    });
    assert_eq!(run(&mut d, Rotation::R0, &tr), vec![Rotation::R0], "no change at all");
    assert_eq!(d.stable(), Some(Rotation::R0));
}

#[test]
fn slow_tilt_to_landscape_changes_once_after_60_degrees_and_800_ms() {
    for (sign, want) in [(1.0, Rotation::R90), (-1.0, Rotation::R270)] {
        let mut d = Detector::new(SETTLE_MS);
        let ang = |t: u64| sign * 90.0 * ((t.saturating_sub(2000)) as f32 / 5000.0).min(1.0);
        let tr = hold(0, 10_000, 250, |t| held(ang(t)));
        let mut changed_at = None;
        let mut seen = vec![Rotation::R0];
        for &(t, v) in &tr {
            d.feed(t, v);
            if let Some(s) = d.stable() {
                if *seen.last().unwrap() != s {
                    seen.push(s);
                    changed_at = Some(t);
                }
            }
        }
        assert_eq!(seen, vec![Rotation::R0, want]);
        // First sample past 60 degrees, then at least 800 ms of them.
        let crossed = tr.iter().find(|(t, _)| ang(*t).abs() >= 60.0).unwrap().0;
        assert!(changed_at.unwrap() >= crossed + 800, "{changed_at:?} vs {crossed}");
        assert!(ang(changed_at.unwrap()).abs() >= 60.0);
    }
}

#[test]
fn tilt_to_50_degrees_and_back_does_nothing() {
    let mut d = Detector::new(SETTLE_MS);
    let tr = hold(0, 6000, 250, |t| held(if t < 3000 { 50.0 * t as f32 / 3000.0 } else { 50.0 * (6000 - t) as f32 / 3000.0 }));
    assert_eq!(run(&mut d, Rotation::R0, &tr), vec![Rotation::R0]);
}

#[test]
fn picked_up_held_and_put_down_changes_once_at_most() {
    let mut rng = Rng(3);
    let mut tr = hold(0, 5000, 1000, |_| FLAT_UP);
    // Lifting: shaken.
    tr.extend(hold(5000, 1000, 250, |_| [rng.next() * 1.6 * G, rng.next() * 1.6 * G, 1.5 * G]));
    tr.extend(hold(6000, 6000, 250, |_| held(92.0)));
    tr.extend(hold(12_000, 1000, 250, |_| [rng.next() * 1.6 * G, rng.next() * 1.6 * G, 1.5 * G]));
    // Put down: first it is tilted past flat, then flat, face up and then face down.
    tr.extend(hold(13_000, 10_000, 1000, |t| if t < 18_000 { FLAT_UP } else { FLAT_DOWN }));
    let mut d = Detector::new(SETTLE_MS);
    assert_eq!(run(&mut d, Rotation::R0, &tr), vec![Rotation::R0, Rotation::R90]);
    assert_eq!(d.stable(), Some(Rotation::R90), "put-down left it alone");
}

#[test]
fn upside_down_is_r180_and_shaking_is_nothing() {
    let mut d = Detector::new(SETTLE_MS);
    assert_eq!(run(&mut d, Rotation::R0, &hold(0, 3000, 250, |_| held(180.0))), vec![Rotation::R0, Rotation::R180]);
    let mut d = Detector::new(SETTLE_MS);
    let mut rng = Rng(9);
    let tr = hold(0, 30_000, 250, |_| {
        let v = held(180.0);
        [v[0] * (1.0 + rng.next()), v[1] * (1.6 + 0.5 * rng.next()), v[2]]
    });
    run(&mut d, Rotation::R0, &tr);
    assert_eq!(d.stable(), None);
    // Enough alternating samples never settle either: a different candidate restarts.
    let mut d = Detector::new(SETTLE_MS);
    let tr = hold(0, 20_000, 250, |t| if (t / 250) % 2 == 0 { held(0.0) } else { held(180.0) });
    run(&mut d, Rotation::R0, &tr);
    assert_eq!(d.stable(), None);
}

#[test]
fn settle_needs_three_samples_and_the_time() {
    let mut d = Detector::new(SETTLE_MS);
    for t in [0, 100, 200] {
        d.feed(t, held(180.0));
    }
    assert_eq!(d.stable(), None, "3 samples but 200 ms");
    d.feed(800, held(180.0));
    assert_eq!(d.stable(), Some(Rotation::R180));
    // A gap (read error) restarts the streak.
    let mut d = Detector::new(SETTLE_MS);
    d.feed(0, held(90.0));
    d.feed(400, held(90.0));
    d.gap();
    d.feed(900, held(90.0));
    d.feed(1200, held(90.0));
    assert_eq!(d.stable(), None);
}

#[test]
fn activity_decides_the_rate() {
    let mut a = Activity::default();
    assert!(!a.feed(0, held(0.0)));
    assert!(!a.feed(1000, held(2.0)));
    assert!(a.feed(1500, [0.5 * G, 0.0, 0.0]), "moved more than 0.15 g");
    // Still again: the window forgets after 2 s.
    assert!(a.feed(3000, held(0.0)));
    assert!(!a.feed(3600, held(0.0)));
    assert!(!a.feed(4000, held(0.0)));
}

// ---------------------------------------------------------------- the axis mapping

fn truth() -> AxisMap {
    AxisMap::parse("x=+y,y=-x,z=+z").unwrap()
}

/// The raw reading of a device whose true mapping is `m`, whose screen-frame reading is `s`.
fn raw_of(m: AxisMap, s: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|j| (0..3).map(|i| m.0[i][j] as f32 * s[i]).sum())
}

/// Reading posture with the UI drawn in `cur`: up in the screen frame.
fn posture(cur: Rotation, roll: f32) -> [f32; 3] {
    let up = match cur {
        Rotation::R0 => [roll, 0.9, 0.0],
        Rotation::R90 => [0.9, roll, 0.0],
        Rotation::R180 => [roll, -0.9, 0.0],
        Rotation::R270 => [-0.9, roll, 0.0],
    };
    [up[0] * G, up[1] * G, 0.4 * G]
}

#[test]
fn pref_format_round_trips_and_rejects_left_handed() {
    for m in [AxisMap::IDENTITY, truth(), AxisMap::parse("x=-x,y=+y,z=-z").unwrap()] {
        assert_eq!(AxisMap::parse(&m.to_pref()), Some(m));
    }
    assert_eq!(AxisMap::IDENTITY.to_pref(), "x=+x,y=+y,z=+z");
    assert_eq!(AxisMap::parse("x=+x,y=+y,z=-z"), None, "mirrored");
    assert_eq!(AxisMap::parse("x=+x,y=+x,z=+z"), None);
    assert_eq!(AxisMap::parse("garbage"), None);
    assert_eq!(truth().apply([1.0, 2.0, 3.0]), [2.0, -1.0, 3.0]);
}

#[test]
fn learns_the_mapping_from_page_turns_in_every_rotation() {
    for m in [truth(), AxisMap::parse("x=-y,y=+x,z=+z").unwrap(), AxisMap::parse("x=+x,y=+y,z=-z").unwrap_or(AxisMap::IDENTITY), AxisMap::parse("x=-x,y=-y,z=+z").unwrap()] {
        for cur in Rotation::ALL {
            let mut l = Learner::default();
            let mut got = None;
            for i in 0..LEARN_SAMPLES {
                assert_eq!(got, None, "not before {LEARN_SAMPLES}");
                let roll = [0.05, -0.08, 0.1, -0.02, 0.0][i as usize];
                got = l.feed(raw_of(m, posture(cur, roll)), cur, None);
            }
            assert_eq!(got, Some(m), "{cur:?}");
        }
    }
}

#[test]
fn learning_refuses_flat_level_shaken_and_ambiguous_samples() {
    let m = truth();
    let cur = Rotation::R0;
    let ok = raw_of(m, posture(cur, 0.0));
    assert!(Learner::candidate(ok, cur).is_some());
    for (name, s) in [
        ("flat", [0.1 * G, 0.1 * G, G]),
        ("flat down", [0.0, 0.2 * G, -G]),
        ("level, vertical", [0.0, G, 0.0]),
        ("diagonal", [0.7 * G, 0.7 * G, 0.1 * G]),
        ("shaken", [0.0, 1.5 * G, 0.4 * G]),
        ("light", [0.0, 0.5 * G, 0.2 * G]),
    ] {
        assert_eq!(Learner::candidate(raw_of(m, s), cur), None, "{name}");
    }
    let mut l = Learner::default();
    assert_eq!(l.feed(raw_of(m, [0.1 * G, 0.1 * G, G]), cur, None), None);
    assert_eq!(l.n, 0);
}

#[test]
fn disagreeing_samples_restart_the_count() {
    let cur = Rotation::R0;
    let a = raw_of(truth(), posture(cur, 0.0));
    let b = raw_of(AxisMap::parse("x=-y,y=+x,z=+z").unwrap(), posture(cur, 0.0));
    let mut l = Learner::default();
    for _ in 0..4 {
        assert_eq!(l.feed(a, cur, None), None);
    }
    assert_eq!(l.n, 4);
    assert_eq!(l.feed(b, cur, None), None);
    assert_eq!(l.n, 1);
}

#[test]
fn the_old_calibration_must_agree() {
    let cur = Rotation::R0;
    let a = raw_of(truth(), posture(cur, 0.0));
    // truth(): screen y is raw -x.
    let right = Some([-1, 0, 0]);
    let wrong = Some([0, 1, 0]);
    let mut l = Learner::default();
    for i in 1..LEARN_SAMPLES {
        assert_eq!(l.feed(a, cur, right), None);
        assert_eq!(l.n, i);
    }
    assert_eq!(l.feed(a, cur, right), Some(truth()));
    let mut l = Learner::default();
    assert_eq!(l.feed(a, cur, wrong), None);
    assert_eq!(l.n, 0);
}

// ---------------------------------------------------------------- the worker

/// A fake sensor that records the threads that read it.
#[derive(Clone)]
struct Fake {
    v: Arc<Mutex<[f32; 3]>>,
    ids: Arc<Mutex<Vec<ThreadId>>>,
    frame: bool,
}

impl Fake {
    fn new(v: [f32; 3]) -> Fake {
        Fake { v: Arc::new(Mutex::new(v)), ids: Arc::default(), frame: false }
    }
    fn set(&self, v: [f32; 3]) {
        *self.v.lock().unwrap() = v;
    }
    fn reads(&self) -> usize {
        self.ids.lock().unwrap().len()
    }
}

impl Accel for Fake {
    fn read(&mut self) -> io::Result<[f32; 3]> {
        self.ids.lock().unwrap().push(std::thread::current().id());
        Ok(*self.v.lock().unwrap())
    }
    fn screen_frame(&self) -> bool {
        self.frame
    }
}

const FAST: Timing = Timing { fast_ms: 4, slow_ms: 15, settle_ms: 30 };

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let t0 = Instant::now();
    while !f() {
        assert!(t0.elapsed() < Duration::from_secs(5), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn core_samples_at_1_hz_when_still_and_4_hz_when_moving() {
    let still = Fake::new(held(0.0));
    let mut core = Core::new(Box::new(still.clone()), Timing::default());
    let mut now = 0;
    while now < 60_000 {
        let (_, period) = core.step(now, Some(AxisMap::IDENTITY));
        now += period;
    }
    assert!((59..=61).contains(&still.reads()), "{} reads in 60 s", still.reads());
    assert_eq!(core.snap.stable, Some(Rotation::R0));

    let moving = Fake::new(held(0.0));
    let mut core = Core::new(Box::new(moving.clone()), Timing::default());
    let (mut now, mut i) = (0, 0);
    while now < 10_000 {
        moving.set(held(if i % 2 == 0 { 0.0 } else { 40.0 }));
        i += 1;
        let (_, period) = core.step(now, Some(AxisMap::IDENTITY));
        now += period;
    }
    assert!((35..=41).contains(&moving.reads()), "{} reads in 10 s", moving.reads());
    // Movement stops: back to 1 Hz after the 2 s window.
    let before = moving.reads();
    moving.set(held(0.0));
    while now < 70_000 {
        let (_, period) = core.step(now, Some(AxisMap::IDENTITY));
        now += period;
    }
    assert!(moving.reads() - before < 70, "{} reads in the next 60 s", moving.reads() - before);
}

#[test]
fn core_without_a_mapping_publishes_readings_but_no_verdict() {
    let f = Fake::new(held(90.0));
    let mut core = Core::new(Box::new(f), FAST);
    for t in 0..10 {
        core.step(t * 10, None);
    }
    assert!(core.snap.raw.is_some() && core.snap.verdict.is_none() && core.snap.stable.is_none());
}

#[test]
fn the_sensor_is_read_on_the_worker_thread_only_and_only_while_wanted() {
    let f = Fake::new(held(0.0));
    let w = Worker::spawn(Box::new(f.clone()), FAST);
    w.set_map(Some(AxisMap::IDENTITY));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(f.reads(), 0, "not wanted: no reads");
    w.set_wanted(true);
    wait_for("samples", || w.snapshot().count >= 8);
    assert_eq!(w.snapshot().stable, Some(Rotation::R0));
    w.pause();
    let n = f.reads();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(f.reads(), n, "paused: no reads");
    let me = std::thread::current().id();
    assert!(f.ids.lock().unwrap().iter().all(|id| *id != me), "a read on the calling thread");
    w.set_wanted(true);
    wait_for("resumed", || f.reads() > n + 3);
    // Dropping ends the thread.
    drop(w);
    std::thread::sleep(Duration::from_millis(60));
    let n = f.reads();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(f.reads(), n);
}

#[test]
fn a_new_mapping_restarts_the_detector() {
    let f = Fake::new(held(90.0));
    let w = Worker::spawn(Box::new(f), FAST);
    w.set_map(Some(AxisMap::IDENTITY));
    w.set_wanted(true);
    wait_for("R90", || w.snapshot().stable == Some(Rotation::R90));
    // Turned the other way round: the same raw reading now means R270.
    w.set_map(AxisMap::parse("x=-x,y=-y,z=+z"));
    wait_for("R270", || w.snapshot().stable == Some(Rotation::R270));
}

// ---------------------------------------------------------------- the UI side

fn rig(v: [f32; 3]) -> (mock::TempRoot, Platform, SimHandle, App, Fake) {
    let root = mock::TempRoot::new("orient");
    let (mut p, st) = sim::headless_in(root.path());
    mock::write_demo_library(&p.system.paths().books).unwrap();
    let mut f = Fake::new(v);
    f.frame = true;
    p.accel = Some(Box::new(f.clone()));
    let mut app = App::new(&p, true);
    app.orient.timing = FAST;
    app.redraw(&mut p, Change::Screen).unwrap();
    (root, p, st, app, f)
}

fn auto_on(app: &mut App) {
    app.prefs.set(rotate::MODE_PREF, "auto");
}

fn advance(app: &mut App, ms: u64) {
    app.skew_ms += ms;
}

/// Starts the worker (through `tick`) and waits for it to settle on `r`.
fn settle_on(app: &mut App, p: &mut Platform, r: Rotation) {
    wait_for("settle", || {
        advance(app, 1);
        // Not a rotation yet: the input is recent.
        let _ = tick(app, p);
        app.orient.snapshot().stable == Some(r)
    });
}

const R180_UP: [f32; 3] = [0.0, -0.954 * G, 0.3 * G];

#[test]
fn off_by_default_nothing_runs() {
    let (_r, mut p, _st, mut app, f) = rig(R180_UP);
    assert_eq!(poll_timeout(&app), None);
    advance(&mut app, 60_000);
    assert_eq!(tick(&mut app, &mut p).unwrap(), None);
    assert!(!app.orient.worker_started(), "no thread");
    assert!(p.accel.is_some(), "the sensor is still in the platform");
    assert_eq!(f.reads(), 0);
}

#[test]
fn auto_waits_for_a_mapping() {
    let root = mock::TempRoot::new("orient-nomap");
    let (mut p, _st) = sim::headless_in(root.path());
    let f = Fake::new(R180_UP);
    p.accel = Some(Box::new(f.clone()));
    let mut app = App::new(&p, true);
    app.orient.timing = FAST;
    auto_on(&mut app);
    assert_eq!(resolve(&app), (None, Source::Unknown));
    assert_eq!(poll_timeout(&app), None, "nothing to watch until the mapping is known");
    advance(&mut app, 60_000);
    // The worker runs (it is learning from page turns) but nothing turns.
    for _ in 0..20 {
        assert_eq!(tick(&mut app, &mut p).unwrap(), None);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rotate::current(&app), Rotation::R0);
    assert_eq!(app.orient.snapshot().stable, None);
    // A reader page turn learns: 5 turns with fresh samples.
    // The 0.2.x calibration (raw y points up the screen) is a hint only.
    app.prefs.set(AXIS_PREF, 1);
    app.prefs.set(SIGN_PREF, 1);
    assert_eq!(resolve(&app), (None, Source::Migrated));
    // The device is held upright in reading posture: raw y reads +up.
    f.set([0.02 * G, 0.954 * G, 0.3 * G]);
    let mut n = 0;
    while resolve(&app).0.is_none() {
        let c = app.orient.snapshot().count;
        wait_for("fresh sample", || app.orient.snapshot().count > c + 1);
        page_turn(&mut app);
        n += 1;
        assert!(n <= 10);
    }
    assert_eq!(n, LEARN_SAMPLES as usize);
    assert_eq!(resolve(&app), (Some(AxisMap::IDENTITY), Source::Learned));
    assert_eq!(app.prefs.str(MAP_PREF), Some("x=+x,y=+y,z=+z"));
    // The old prefs are left alone, and no longer read.
    assert_eq!(app.prefs.get_or(AXIS_PREF, 9usize), 1);
    forget_mapping(&mut app);
    assert!(app.prefs.str(MAP_PREF).is_none());
    assert_eq!(resolve(&app).1, Source::Migrated);
}

#[test]
fn the_kernel_matrix_wins_over_everything() {
    let (_r, _p, _st, mut app, _f) = rig(R180_UP);
    assert!(app.orient.kernel_frame);
    app.prefs.set(MAP_PREF, "x=-x,y=-y,z=+z");
    app.prefs.set(AXIS_PREF, 0);
    app.prefs.set(SIGN_PREF, 1);
    assert_eq!(resolve(&app), (Some(AxisMap::IDENTITY), Source::Kernel));
    app.orient.kernel_frame = false;
    assert_eq!(resolve(&app), (AxisMap::parse("x=-x,y=-y,z=+z"), Source::Learned), "the old prefs are not read once orient.map exists");
    app.prefs.set(MAP_PREF, "nonsense");
    assert_eq!(resolve(&app), (None, Source::Migrated));
    app.prefs.remove(AXIS_PREF);
    assert_eq!(resolve(&app), (None, Source::Unknown));
}

fn touch(st: &SimHandle, phase: TouchPhase, t: u64) {
    st.borrow_mut().script.push_back(vec![Event::Touch { id: 1, phase, x: 400, y: 5, time_ms: t }]);
}

#[test]
fn the_gate_holds_back_the_rotation_and_it_is_applied_once_allowed() {
    let (_r, mut p, st, mut app, _f) = rig(R180_UP);
    auto_on(&mut app);
    assert_eq!(poll_timeout(&app), Some(POLL));
    advance(&mut app, 60_000);
    app.idle_from = 0;
    // Start the worker and let it settle on R180 while input is recent: held back.
    app.idle_from = app.now_ms();
    wait_for("settle", || {
        let _ = tick(&mut app, &mut p);
        app.orient.snapshot().stable == Some(Rotation::R180)
    });
    assert_eq!(rotate::current(&app), Rotation::R0, "within 1 s of input");
    assert_eq!(tick(&mut app, &mut p).unwrap(), None);
    // A finger is down: held back however long ago the last input was.
    touch(&st, TouchPhase::Down, 1);
    app.step(&mut p, None).unwrap();
    advance(&mut app, 10_000);
    assert_eq!(tick(&mut app, &mut p).unwrap(), None, "finger down");
    assert_eq!(rotate::current(&app), Rotation::R0);
    // Finger up: still the input was just now.
    touch(&st, TouchPhase::Up, 50);
    app.step(&mut p, None).unwrap();
    advance(&mut app, 400);
    assert_eq!(tick(&mut app, &mut p).unwrap(), None, "400 ms after input");
    advance(&mut app, 700);
    assert_eq!(tick(&mut app, &mut p).unwrap(), Some(Change::Screen));
    assert_eq!(rotate::current(&app), Rotation::R180);
    // Nothing more to do now.
    advance(&mut app, 5000);
    assert_eq!(tick(&mut app, &mut p).unwrap(), None);
}

#[test]
fn cooldown_after_an_automatic_rotation() {
    let (_r, mut p, _st, mut app, f) = rig(R180_UP);
    auto_on(&mut app);
    advance(&mut app, 60_000);
    settle_on(&mut app, &mut p, Rotation::R180);
    assert_eq!(rotate::current(&app), Rotation::R180, "applied by settle_on's ticks once quiet");
    // Turned back at once: held back for 2 s after the first rotation.
    f.set(held(0.0));
    wait_for("back to portrait", || app.orient.snapshot().stable == Some(Rotation::R0));
    advance(&mut app, 1200);
    assert_eq!(tick(&mut app, &mut p).unwrap(), None, "cooldown");
    assert_eq!(rotate::current(&app), Rotation::R180);
    advance(&mut app, 1000);
    assert_eq!(tick(&mut app, &mut p).unwrap(), Some(Change::Screen));
    assert_eq!(rotate::current(&app), Rotation::R0);
}

#[test]
fn leaving_auto_and_sleeping_stop_the_sensor() {
    let (_r, mut p, _st, mut app, f) = rig(held(0.0));
    auto_on(&mut app);
    settle_on(&mut app, &mut p, Rotation::R0);
    app.prefs.set(rotate::MODE_PREF, "portrait");
    tick(&mut app, &mut p).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    let n = f.reads();
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(f.reads(), n, "auto off: no reads");
    auto_on(&mut app);
    tick(&mut app, &mut p).unwrap();
    wait_for("running again", || f.reads() > n + 3);
    pause(&mut app);
    let n = f.reads();
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(f.reads(), n, "paused for suspend");
    tick(&mut app, &mut p).unwrap();
    wait_for("woken", || f.reads() > n + 3);
}

#[test]
fn still_device_costs_the_ui_thread_nothing() {
    let (_r, mut p, st, mut app, f) = rig(held(0.0));
    auto_on(&mut app);
    // Real default timing is not needed to prove the UI side: it only looks.
    advance(&mut app, 60_000);
    settle_on(&mut app, &mut p, Rotation::R0);
    let presents = st.borrow().refreshes.len();
    let (mut virt, mut spent, mut ticks) = (0u64, Duration::ZERO, 0u32);
    while virt < 120_000 {
        let w = poll_timeout(&app).unwrap();
        app.skew_ms += w.as_millis() as u64;
        virt += w.as_millis() as u64;
        let t0 = Instant::now();
        let c = tick(&mut app, &mut p).unwrap();
        spent += t0.elapsed();
        ticks += 1;
        assert_eq!(c, None);
    }
    assert_eq!(st.borrow().refreshes.len(), presents, "no redraw");
    let me = std::thread::current().id();
    assert!(f.ids.lock().unwrap().iter().all(|id| *id != me), "no sensor read on the UI thread");
    eprintln!("AFTER: {ticks} ticks over {virt} virtual ms, orient::tick took {:?} in total = {:.3} ms per simulated second, 0 sensor reads on the UI thread", spent, spent.as_secs_f64() * 1000.0 / (virt as f64 / 1000.0));
}

#[test]
fn the_orientation_page_shows_the_worker_and_forgets() {
    let (_r, mut p, _st, mut app, _f) = rig(held(0.0));
    app.screen = Screen::Setting(crate::settings::Page::Orientation);
    assert!(on_orientation_page(&app));
    refresh(&mut app, &mut p);
    wait_for("first reading", || refresh(&mut app, &mut p) && app.orient.view.raw.is_some());
    app.redraw(&mut p, Change::Screen).unwrap();
    assert!(app.orient.view.screen.is_some());
    // Without auto-rotate the page alone makes the worker run, and leaving stops it.
    app.screen = Screen::Root(crate::app::Tab::Home);
    tick(&mut app, &mut p).unwrap();
    app.prefs.set(MAP_PREF, "x=+y,y=-x,z=+z");
    app.orient.kernel_frame = false;
    app.screen = Screen::Setting(crate::settings::Page::Orientation);
    app.redraw(&mut p, Change::Screen).unwrap();
    forget_mapping(&mut app);
    assert_eq!(resolve(&app).1, Source::Unknown);
    app.redraw(&mut p, Change::Screen).unwrap();
}

#[test]
fn key_test_page_shows_keys_and_does_not_act() {
    let (_r, mut p, st, mut app, _f) = rig(held(0.0));
    app.screen = Screen::Setting(crate::settings::Page::KeyTest);
    crate::orient::key_test_open(&mut app);
    app.redraw(&mut p, Change::Screen).unwrap();
    let ev = |key, down, t| Event::Key { key, down, time_ms: t };
    st.borrow_mut().script.push_back(vec![ev(Key::Home, true, 5000), ev(Key::Home, false, 5050), ev(Key::Other(30), true, 5100)]);
    app.step(&mut p, None).unwrap();
    assert_eq!(app.screen, Screen::Setting(crate::settings::Page::KeyTest), "home was not acted on");
    let lines: Vec<String> = app.orient.keys.iter().map(|k| k.text()).collect();
    assert_eq!(lines[0], "code 30 (A) down, Rosie: Other(30)");
    assert_eq!(lines[2], "code 114 (VOLUMEDOWN) down, Rosie: Home");
    for i in 0..20 {
        app.orient.keys.push_front(KeyLine { code: i, key: Key::Menu, down: true });
        app.orient.keys.truncate(KEY_LINES);
    }
    assert_eq!(app.orient.keys.len(), KEY_LINES);
    crate::orient::raw_codes(&mut app).for_each(drop);
    app.screen = Screen::Root(crate::app::Tab::Home);
    crate::orient::raw_codes(&mut app).for_each(drop);
}
