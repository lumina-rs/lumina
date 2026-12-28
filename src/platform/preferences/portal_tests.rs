use super::*;

use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use futures_lite::future::block_on;
use zbus::connection::Builder;
use zbus::object_server::SignalEmitter;

use Setting::{Accent, Flag, Float, Level, Text};

const PATH: &str = "/org/freedesktop/portal/desktop";

/// How long a test waits for a message across a socket pair before it fails:
/// any machine delivers one in far less, so only a broken watcher waits it
/// out.
const DELIVERY: Duration = Duration::from_secs(10);

/// A setting in the type the portal reports it: the standard keys' levels and
/// RGB accent tuples, GNOME's flags and text-scaling doubles, kdeglobals' text.
#[derive(Debug, Clone, Copy)]
enum Setting {
    Level(u32),
    Flag(bool),
    Float(f64),
    Accent(f64, f64, f64),
    Text(&'static str),
}

impl Setting {
    fn value(self) -> Value<'static> {
        match self {
            Level(level) => Value::U32(level),
            Flag(flag) => Value::Bool(flag),
            Float(factor) => Value::F64(factor),
            Accent(r, g, b) => Value::from((r, g, b)),
            Text(text) => Value::from(text),
        }
    }
}

/// A namespace, a key, and the setting the portal reports for it.
type Entry = (&'static str, &'static str, Setting);

fn namespaces(entries: &[Entry]) -> Namespaces {
    let mut all = Namespaces::new();
    for (namespace, key, setting) in entries {
        all.entry((*namespace).to_owned())
            .or_default()
            .insert((*key).to_owned(), setting.value().try_into().unwrap());
    }
    all
}

/// The preferences once the portal has reported `entries`, in order.
fn preferences(entries: &[Entry]) -> SystemPreferences {
    let mut reported = Reported::default();
    for (namespace, key, setting) in entries {
        reported.take(namespace, key, &setting.value());
    }
    reported.preferences()
}

const ALL_STANDARD_KEYS_SET: [Entry; 3] = [
    (APPEARANCE, "color-scheme", Level(1)),
    (APPEARANCE, "contrast", Level(1)),
    (APPEARANCE, "reduced-motion", Level(1)),
];

const ALL_SET: SystemPreferences = SystemPreferences::new()
    .with_color_scheme(ColorScheme::Dark)
    .with_motion(MotionPreference::Reduce)
    .with_contrast(ContrastPreference::More);

const REDUCED_MOTION: SystemPreferences = NOTHING_SET.with_motion(MotionPreference::Reduce);

const MORE_CONTRAST: SystemPreferences = NOTHING_SET.with_contrast(ContrastPreference::More);

const NOTHING_SET: SystemPreferences = SystemPreferences::new();

#[test]
fn nothing_reported_reads_as_the_defaults() {
    assert_eq!(NOTHING_SET, SystemPreferences::default());
    assert_eq!(preferences(&[]), NOTHING_SET);
}

#[test]
fn each_standard_key_reads_its_own_axis() {
    let dark = SystemPreferences {
        color_scheme: ColorScheme::Dark,
        ..NOTHING_SET
    };
    assert_eq!(preferences(&[(APPEARANCE, "color-scheme", Level(1))]), dark);
    assert_eq!(
        preferences(&[(APPEARANCE, "contrast", Level(1))]),
        MORE_CONTRAST
    );
    assert_eq!(
        preferences(&[(APPEARANCE, "reduced-motion", Level(1))]),
        REDUCED_MOTION
    );
    assert_eq!(preferences(&ALL_STANDARD_KEYS_SET), ALL_SET);
}

#[test]
fn no_preference_light_and_unknown_levels_read_as_the_defaults() {
    for key in ["color-scheme", "contrast", "reduced-motion"] {
        for level in [0, 2, 3, u32::MAX] {
            let mut entries = ALL_STANDARD_KEYS_SET.to_vec();
            entries.push((APPEARANCE, key, Level(level)));
            let mut expected = ALL_SET;
            match key {
                "color-scheme" => expected.color_scheme = ColorScheme::Light,
                "contrast" => expected.contrast = ContrastPreference::NoPreference,
                _ => expected.motion = MotionPreference::NoPreference,
            }
            assert_eq!(preferences(&entries), expected, "{key} = {level}");
        }
    }
}

#[test]
fn a_value_of_the_wrong_type_reads_as_no_preference() {
    for not_a_level in [Value::I32(1), Value::Bool(true), Value::from("1")] {
        let mut reported = Reported::default();
        reported.take(APPEARANCE, "reduced-motion", &not_a_level);
        assert_eq!(
            reported.motion,
            Some(MotionPreference::NoPreference),
            "{not_a_level:?}"
        );
    }
    assert_eq!(
        preferences(&[(GNOME_INTERFACE, "enable-animations", Level(0))]),
        NOTHING_SET,
        "a level where GNOME has a flag"
    );
    assert_eq!(
        preferences(&[(KDE_GLOBALS, "AnimationDurationFactor", Level(0))]),
        NOTHING_SET,
        "a level where kdeglobals has text"
    );
}

#[test]
fn keys_the_reader_does_not_read_change_nothing() {
    let mut entries = ALL_STANDARD_KEYS_SET.to_vec();
    entries.extend([
        (APPEARANCE, "reduced-transparency", Level(0)),
        (APPEARANCE, "Color-Scheme", Level(0)),
        (GNOME_INTERFACE, "reduced-motion", Level(0)),
        (
            "org.kde.kdeglobals.General",
            "AnimationDurationFactor",
            Text("1"),
        ),
    ]);
    assert_eq!(preferences(&entries), ALL_SET);
}

#[test]
fn accent_color_reads_valid_srgb_tuples_and_ignores_out_of_range() {
    let expected = NOTHING_SET.with_accent_color(Some(Color::srgb(0.2, 0.5, 0.9)));
    assert_eq!(
        preferences(&[(APPEARANCE, "accent-color", Accent(0.2, 0.5, 0.9))]),
        expected
    );

    // Out-of-range, non-finite, or wrong-type values clear the accent per XDG spec.
    for invalid in [
        Accent(-0.1, 0.5, 0.5),
        Accent(0.5, 1.1, 0.5),
        Accent(0.5, 0.5, f64::NAN),
        Accent(f64::INFINITY, 0.5, 0.5),
        Level(0),
        Text("#ff0000"),
    ] {
        assert_eq!(
            preferences(&[
                (APPEARANCE, "accent-color", Accent(0.2, 0.5, 0.9)),
                (APPEARANCE, "accent-color", invalid),
            ]),
            NOTHING_SET,
            "{invalid:?}"
        );
    }
}

#[test]
fn gnome_text_scaling_factor_reads_clamps_and_sanitizes() {
    assert_eq!(
        preferences(&[(GNOME_INTERFACE, "text-scaling-factor", Float(1.25))]),
        NOTHING_SET.with_text_scale(1.25)
    );
    assert_eq!(
        preferences(&[(GNOME_INTERFACE, "text-scaling-factor", Float(0.25))]),
        NOTHING_SET.with_text_scale(crate::api::MIN_TEXT_SCALE)
    );
    assert_eq!(
        preferences(&[(GNOME_INTERFACE, "text-scaling-factor", Float(6.0))]),
        NOTHING_SET.with_text_scale(crate::api::MAX_TEXT_SCALE)
    );
    for invalid in [
        Float(0.0),
        Float(-1.0),
        Float(f64::NAN),
        Float(f64::INFINITY),
        Text("1.25"),
    ] {
        assert_eq!(
            preferences(&[(GNOME_INTERFACE, "text-scaling-factor", invalid)]),
            NOTHING_SET,
            "{invalid:?}"
        );
    }
}

#[test]
fn accent_color_and_text_scale_changes_wake_once_and_suppress_restatements() {
    let portal = FakePortal::answering(&[
        (APPEARANCE, "accent-color", Accent(0.2, 0.4, 0.8)),
        (GNOME_INTERFACE, "text-scaling-factor", Float(1.25)),
    ]);
    let (watcher, peer) = watch(Some(portal));
    assert_eq!(
        watcher.first_reading(),
        NOTHING_SET
            .with_accent_color(Some(Color::srgb(0.2, 0.4, 0.8)))
            .with_text_scale(1.25)
    );
    let (count, wakes) = count_wakes(&watcher);

    // Restatements wake nothing.
    peer.emit(APPEARANCE, "accent-color", Accent(0.2, 0.4, 0.8));
    peer.emit(GNOME_INTERFACE, "text-scaling-factor", Float(1.25));
    // A real text-scale update wakes once.
    peer.emit(GNOME_INTERFACE, "text-scaling-factor", Float(1.5));
    wakes
        .recv_timeout(DELIVERY)
        .expect("text scale change wakes the owner");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        watcher.take_change(),
        Some(
            NOTHING_SET
                .with_accent_color(Some(Color::srgb(0.2, 0.4, 0.8)))
                .with_text_scale(1.5)
        )
    );

    // An out-of-range accent clears back to None and wakes once.
    peer.emit(APPEARANCE, "accent-color", Accent(-1.0, -1.0, -1.0));
    wakes
        .recv_timeout(DELIVERY)
        .expect("clearing accent wakes the owner");
    assert_eq!(count.load(Ordering::SeqCst), 2);
    assert_eq!(
        watcher.take_change(),
        Some(NOTHING_SET.with_text_scale(1.5))
    );
}

#[test]
fn without_a_standard_key_gnomes_own_settings_stand_in() {
    assert_eq!(
        preferences(&[(GNOME_INTERFACE, "enable-animations", Flag(false))]),
        REDUCED_MOTION
    );
    assert_eq!(
        preferences(&[(GNOME_INTERFACE, "enable-animations", Flag(true))]),
        NOTHING_SET
    );
    assert_eq!(
        preferences(&[(GNOME_ACCESSIBILITY, "high-contrast", Flag(true))]),
        MORE_CONTRAST
    );
    assert_eq!(
        preferences(&[(GNOME_ACCESSIBILITY, "high-contrast", Flag(false))]),
        NOTHING_SET
    );
}

#[test]
fn without_a_standard_key_an_instant_kde_animation_factor_reduces_motion() {
    for instant in ["0", "0.0", " 0 ", "-0"] {
        assert_eq!(
            preferences(&[(KDE_GLOBALS, "AnimationDurationFactor", Text(instant))]),
            REDUCED_MOTION,
            "{instant:?}"
        );
    }
    for animated in ["0.25", "1", "4", "", "instant"] {
        assert_eq!(
            preferences(&[(KDE_GLOBALS, "AnimationDurationFactor", Text(animated))]),
            NOTHING_SET,
            "{animated:?}"
        );
    }
}

#[test]
fn a_standard_key_outranks_the_desktops_own_whichever_comes_first() {
    let desktop_keys = [
        (GNOME_INTERFACE, "enable-animations", Flag(false)),
        (KDE_GLOBALS, "AnimationDurationFactor", Text("0")),
        (GNOME_ACCESSIBILITY, "high-contrast", Flag(true)),
    ];
    let standard_keys = [
        (APPEARANCE, "reduced-motion", Level(0)),
        (APPEARANCE, "contrast", Level(0)),
    ];
    let desktop_first: Vec<Entry> = desktop_keys.iter().chain(&standard_keys).copied().collect();
    let standard_first: Vec<Entry> = standard_keys.iter().chain(&desktop_keys).copied().collect();
    assert_eq!(preferences(&desktop_first), NOTHING_SET);
    assert_eq!(preferences(&standard_first), NOTHING_SET);
}

#[test]
fn a_read_takes_every_namespace_it_answers() {
    let mut reported = Reported::default();
    reported.take_all(&namespaces(&[
        (APPEARANCE, "color-scheme", Level(1)),
        (GNOME_INTERFACE, "enable-animations", Flag(false)),
        (GNOME_ACCESSIBILITY, "high-contrast", Flag(true)),
        ("org.gnome.desktop.sound", "event-sounds", Flag(true)),
    ]));
    assert_eq!(reported.preferences(), ALL_SET);

    let mut nothing = Reported::default();
    nothing.take_all(&Namespaces::new());
    assert_eq!(nothing.preferences(), NOTHING_SET);
}

/// The portal's Settings interface as a test serves it: `settings` is what
/// `ReadAll` answers, of the namespaces asked for, held back until `gate`
/// passes a message or closes. `entered` hears of each `ReadAll`.
struct FakePortal {
    settings: Vec<Entry>,
    entered: Option<mpsc::Sender<()>>,
    gate: Option<async_channel::Receiver<()>>,
}

impl FakePortal {
    fn answering(settings: &[Entry]) -> Self {
        Self {
            settings: settings.to_vec(),
            entered: None,
            gate: None,
        }
    }
}

#[zbus::interface(name = "org.freedesktop.portal.Settings")]
impl FakePortal {
    async fn read_all(&self, requested: Vec<String>) -> Namespaces {
        if let Some(entered) = &self.entered {
            let _ = entered.send(());
        }
        if let Some(gate) = &self.gate {
            let _ = gate.recv().await;
        }
        let mut all = namespaces(&self.settings);
        all.retain(|namespace, _| requested.contains(namespace));
        all
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: Value<'_>,
    ) -> zbus::Result<()>;
}

/// The other end of a watcher's connection.
struct Peer {
    connection: zbus::Connection,
}

impl Peer {
    fn emit(&self, namespace: &str, key: &str, setting: Setting) {
        let emitter = SignalEmitter::new(&self.connection, PATH).unwrap();
        block_on(FakePortal::setting_changed(
            &emitter,
            namespace,
            key,
            setting.value(),
        ))
        .unwrap();
    }
}

/// A watcher on one end of a socket pair and a peer on the other, serving
/// `portal` at the portal's path or, given none, nothing there: it answers
/// the portal's calls with an error, as a bus does with no portal installed.
fn watch(portal: Option<FakePortal>) -> (Watcher, Peer) {
    let (theirs, ours) = UnixStream::pair().unwrap();
    let watcher = Watcher::start_with(Builder::async_io_unix_stream(ours).p2p().build());
    let peer = Builder::async_io_unix_stream(theirs)
        .server(zbus::Guid::generate())
        .unwrap()
        .p2p();
    // A connection answers calls, even with an error, only once its object
    // server serves something, and it has to from the start: a call that
    // arrives before then is never answered. So with no portal, the peer
    // serves one somewhere else.
    let peer = match portal {
        Some(portal) => peer.serve_at(PATH, portal),
        None => peer.serve_at("/elsewhere", FakePortal::answering(&[])),
    };
    let connection = block_on(peer.unwrap().build()).unwrap();
    (watcher, Peer { connection })
}

/// Counts the watcher's wakes and passes each on to the receiver.
fn count_wakes(watcher: &Watcher) -> (Arc<AtomicUsize>, mpsc::Receiver<()>) {
    let count = Arc::new(AtomicUsize::new(0));
    let (woken, wakes) = mpsc::channel();
    let counted = Arc::clone(&count);
    watcher.set_wake(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        let _ = woken.send(());
    }));
    (count, wakes)
}

#[test]
fn the_first_reading_is_the_portals() {
    let (watcher, _peer) = watch(Some(FakePortal::answering(&ALL_STANDARD_KEYS_SET)));
    assert_eq!(watcher.first_reading(), ALL_SET);
    assert_eq!(
        watcher.take_change(),
        None,
        "the caller holds the first reading"
    );
}

#[test]
fn the_first_reading_asks_for_the_desktops_own_keys_too() {
    let portal = FakePortal::answering(&[
        (GNOME_INTERFACE, "enable-animations", Flag(false)),
        (GNOME_ACCESSIBILITY, "high-contrast", Flag(true)),
    ]);
    let (watcher, _peer) = watch(Some(portal));
    let expected = SystemPreferences {
        motion: MotionPreference::Reduce,
        contrast: ContrastPreference::More,
        ..NOTHING_SET
    };
    assert_eq!(watcher.first_reading(), expected);
}

#[test]
fn a_change_reaches_the_owner_and_wakes_it_once() {
    let (watcher, peer) = watch(Some(FakePortal::answering(&[(
        APPEARANCE,
        "reduced-motion",
        Level(0),
    )])));
    assert_eq!(watcher.first_reading(), NOTHING_SET);
    let (count, wakes) = count_wakes(&watcher);
    peer.emit(APPEARANCE, "reduced-motion", Level(1));
    wakes
        .recv_timeout(DELIVERY)
        .expect("the change wakes the owner");
    assert_eq!(watcher.take_change(), Some(REDUCED_MOTION));
    assert_eq!(watcher.take_change(), None, "taken once");
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn a_desktops_own_key_is_followed_where_it_has_no_standard_one() {
    let (watcher, peer) = watch(Some(FakePortal::answering(&[(
        KDE_GLOBALS,
        "AnimationDurationFactor",
        Text("1"),
    )])));
    assert_eq!(watcher.first_reading(), NOTHING_SET);
    let (_count, wakes) = count_wakes(&watcher);
    peer.emit(KDE_GLOBALS, "AnimationDurationFactor", Text("0"));
    wakes
        .recv_timeout(DELIVERY)
        .expect("the change wakes the owner");
    assert_eq!(watcher.take_change(), Some(REDUCED_MOTION));
}

#[test]
fn a_signal_that_leaves_the_preferences_as_they_were_wakes_nothing() {
    let portal = FakePortal::answering(&[
        (APPEARANCE, "color-scheme", Level(1)),
        (APPEARANCE, "reduced-motion", Level(0)),
    ]);
    let (watcher, peer) = watch(Some(portal));
    watcher.first_reading();
    let (count, wakes) = count_wakes(&watcher);
    // A restatement, and a desktop's own key that the standard one outranks.
    peer.emit(APPEARANCE, "color-scheme", Level(1));
    peer.emit(GNOME_INTERFACE, "enable-animations", Flag(false));
    // Signals arrive in order: once this one has woken the owner, the two
    // before it have been read.
    peer.emit(APPEARANCE, "contrast", Level(1));
    wakes
        .recv_timeout(DELIVERY)
        .expect("the contrast change wakes the owner");
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "only the contrast change woke it"
    );
    let expected = SystemPreferences {
        color_scheme: ColorScheme::Dark,
        contrast: ContrastPreference::More,
        ..NOTHING_SET
    };
    assert_eq!(watcher.take_change(), Some(expected));
}

#[test]
fn a_change_to_a_key_the_reader_does_not_read_is_not_followed() {
    let (watcher, peer) = watch(Some(FakePortal::answering(&[])));
    watcher.first_reading();
    let (count, wakes) = count_wakes(&watcher);
    peer.emit("org.kde.kdeglobals.General", "color-scheme", Level(1));
    peer.emit(APPEARANCE, "contrast", Level(1));
    wakes
        .recv_timeout(DELIVERY)
        .expect("the contrast change wakes the owner");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        watcher.take_change(),
        Some(MORE_CONTRAST),
        "the colour scheme stayed light"
    );
}

/// Asserts that `watcher`'s first reading is the defaults and came before the
/// timeout. A wait that runs out ends at or past `started` +
/// [`FIRST_READING_TIMEOUT`], so an earlier return means the watcher answered;
/// a failure to connect or a missing interface answers in microseconds.
fn assert_defaults_without_waiting(watcher: &Watcher) {
    assert_eq!(watcher.first_reading(), NOTHING_SET);
    let waited = watcher.started.elapsed();
    assert!(waited < FIRST_READING_TIMEOUT, "waited {waited:?}");
}

#[test]
fn a_peer_without_the_portal_reads_the_defaults_without_waiting() {
    let (watcher, _peer) = watch(None);
    assert_defaults_without_waiting(&watcher);
}

#[test]
fn a_bus_that_cannot_be_reached_reads_the_defaults_without_waiting() {
    let watcher = Watcher::start_with(async { Err(zbus::Error::Failure("no session bus".into())) });
    assert_defaults_without_waiting(&watcher);
}

#[test]
fn a_change_made_while_the_read_is_in_flight_still_arrives() {
    let (entered, in_read) = mpsc::channel();
    let (release, gate) = async_channel::bounded(1);
    let portal = FakePortal {
        entered: Some(entered),
        gate: Some(gate),
        ..FakePortal::answering(&[(APPEARANCE, "contrast", Level(0))])
    };
    let (watcher, peer) = watch(Some(portal));
    let (_count, wakes) = count_wakes(&watcher);
    in_read
        .recv_timeout(DELIVERY)
        .expect("the watcher asks the portal");
    // The read answers with the contrast as it was before this change.
    peer.emit(APPEARANCE, "contrast", Level(1));
    release.try_send(()).unwrap();
    wakes
        .recv_timeout(DELIVERY)
        .expect("the change made during the read wakes the owner");
    assert_eq!(watcher.take_change(), Some(MORE_CONTRAST));
}

#[test]
fn a_reading_past_the_timeout_arrives_as_a_change() {
    let (release, gate) = async_channel::bounded(1);
    let portal = FakePortal {
        gate: Some(gate),
        ..FakePortal::answering(&[(APPEARANCE, "color-scheme", Level(1))])
    };
    let (watcher, _peer) = watch(Some(portal));
    // Asked on a thread of its own, so a watcher that waits past its timeout
    // fails the test instead of hanging it: the gate opens either way.
    let first = std::thread::scope(|scope| {
        let (read, first) = mpsc::channel();
        let watcher = &watcher;
        scope.spawn(move || read.send(watcher.first_reading()));
        let reading = first.recv_timeout(FIRST_READING_TIMEOUT + DELIVERY);
        if reading.is_err() {
            let _ = release.try_send(());
        }
        reading.expect("the first reading stops waiting at the timeout")
    });
    assert_eq!(first, NOTHING_SET, "the portal has not answered yet");
    assert!(
        watcher.started.elapsed() >= FIRST_READING_TIMEOUT,
        "the watcher waited out its timeout"
    );
    let (count, wakes) = count_wakes(&watcher);
    release.try_send(()).unwrap();
    wakes
        .recv_timeout(DELIVERY)
        .expect("the late reading wakes the owner");
    let dark = SystemPreferences {
        color_scheme: ColorScheme::Dark,
        ..NOTHING_SET
    };
    assert_eq!(watcher.take_change(), Some(dark));
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

/// Drops `watcher` on a thread of its own and waits for the drop to return.
fn drop_in_time(watcher: Watcher) {
    let (dropped, returned) = mpsc::channel();
    std::thread::spawn(move || {
        drop(watcher);
        let _ = dropped.send(());
    });
    returned
        .recv_timeout(DELIVERY)
        .expect("dropping the watcher ends its thread");
}

#[test]
fn dropping_a_watcher_mid_read_ends_its_thread() {
    let (entered, in_read) = mpsc::channel();
    let (_release, gate) = async_channel::bounded::<()>(1);
    let portal = FakePortal {
        entered: Some(entered),
        gate: Some(gate),
        ..FakePortal::answering(&[])
    };
    let (watcher, _peer) = watch(Some(portal));
    in_read
        .recv_timeout(DELIVERY)
        .expect("the watcher asks the portal");
    drop_in_time(watcher);
}

#[test]
fn dropping_a_watcher_still_connecting_ends_its_thread() {
    drop_in_time(Watcher::start_with(std::future::pending()));
}

#[test]
fn detect_returns_whatever_the_machine_has() {
    // A session bus with a portal, one without, or none at all: each answers
    // or times out. The slack is for a loaded test machine, not for the
    // reader.
    let asked = Instant::now();
    let _ = detect();
    assert!(asked.elapsed() < FIRST_READING_TIMEOUT + Duration::from_secs(5));
}
