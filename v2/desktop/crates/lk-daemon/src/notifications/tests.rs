#![allow(clippy::unwrap_used)]

use super::{icons::tests::picture, launch::Launch, *};
use lk_proto::APP_ID;
use std::{
    collections::HashMap,
    process::Stdio,
    sync::atomic::{AtomicU32, Ordering},
};
use tempfile::{TempDir, tempdir};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::{
        Semaphore,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    },
    task::JoinHandle,
    time,
};
use zbus::{Connection, connection::Builder, zvariant::OwnedValue};

const IFACE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

fn post(key: &str, popup: bool) -> NotifPost {
    NotifPost {
        seq: 17,
        key: key.into(),
        app: "WhatsApp".into(),
        package: "com.whatsapp".into(),
        title: "Mom".into(),
        conversation: None,
        text: "<hello> & goodbye".into(),
        time: 0,
        popup,
        reply: Some("action-id".into()),
        icon: None,
        icon_png: None,
    }
}

fn text(key: &str, text: &str) -> NotifPost {
    NotifPost { text: text.into(), ..post(key, true) }
}

#[test]
fn history_is_bounded_and_replies_use_the_correct_phone() -> Result<()> {
    let dir = tempdir()?;
    let notifications = Notifications::new(dir.path().into(), Change::new())?;
    notifications.post("phone-a", post("same-key", false))?;
    notifications.post("phone-b", post("same-key", true))?;
    let recent = notifications.snapshot();
    assert!(recent[1].missed);
    assert!(!recent[0].missed);
    assert_ne!(recent[0].key, recent[1].key);
    for entry in recent {
        let (phone, reply) = notifications.reply(&entry.key, "Yes".into())?;
        assert_eq!(phone, entry.phone);
        assert!(matches!(
            reply,
            Control::NotifReply { ref key, ref action, .. } if key == "same-key" && action == "action-id"
        ));
    }

    notifications.remove("phone-a", "same-key");
    let recent = notifications.snapshot();
    assert_eq!(recent.len(), 2);
    assert!(notifications.reply(&recent[1].key, "Yes".into()).is_err());
    assert!(notifications.reply(&recent[0].key, "Yes".into()).is_ok());
    notifications.revoke("phone-b");
    assert!(notifications.reply(&recent[0].key, "Yes".into()).is_err());

    for key in 0..=RECENT_LIMIT {
        notifications.post("phone-a", post(&format!("key-{key}"), true))?;
    }
    assert_eq!(notifications.snapshot().len(), RECENT_LIMIT);
    assert_eq!(notifications.state().popups.len(), POPUP_LIMIT);
    notifications.clear();
    assert!(notifications.snapshot().is_empty() && notifications.state().popups.is_empty());
    assert!(notifications.post("phone-a", post("", true)).is_err());
    assert!(notifications.post("phone-a", post(&"k".repeat(KEY_LIMIT + 1), true)).is_err());
    Ok(())
}

#[test]
fn a_repeated_post_changes_nothing() -> Result<()> {
    let dir = tempdir()?;
    let notifications = Notifications::new(dir.path().into(), Change::new())?;
    let count = || notifications.snapshot().len();
    notifications.post("phone", post("chat", true))?;
    notifications.post("phone", post("chat", true))?;
    notifications.post("phone", post("chat", false))?;
    assert_eq!(count(), 1);
    assert!(!notifications.snapshot()[0].missed && notifications.snapshot()[0].can_reply);
    // It is remembered longer than it is listed.
    notifications.clear();
    notifications.post("phone", post("chat", true))?;
    assert_eq!(count(), 0);
    // Other words, another chat and another phone are news.
    notifications.post("phone", text("chat", "new"))?;
    notifications.post("phone", post("chat", true))?;
    notifications.post("phone", post("other chat", true))?;
    notifications.post("other phone", post("chat", true))?;
    assert_eq!(count(), 4);
    // The user has read "hello" on the phone. When it comes again, somebody wrote it again.
    notifications.remove("phone", "chat");
    notifications.post("phone", post("chat", true))?;
    assert_eq!(count(), 5);
    Ok(())
}

#[test]
fn a_popup_that_waited_too_long_becomes_missed() -> Result<()> {
    let dir = tempdir()?;
    let notifications = Notifications::new(dir.path().into(), Change::new())?;
    notifications.post("phone", post("old", true))?;
    notifications.post("phone", post("new", true))?;
    let age = |popup: &mut Popup| popup.received_at -= POPUP_TTL;
    notifications.state().popups.values_mut().filter(|popup| popup.id == 1).for_each(age);
    assert!(notifications.expire(&BTreeMap::new()).is_some());
    let missed: Vec<_> = notifications.snapshot().iter().map(|entry| entry.missed).collect();
    assert_eq!(missed, [false, true]);
    Ok(())
}

#[derive(Debug)]
struct Shown {
    id: u32,
    replaces: u32,
    name: String,
    icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    desktop_entry: Option<String>,
    image: Option<String>,
}

#[derive(Debug)]
enum Call {
    Notify(Shown),
    Close(u32),
}

struct Fake {
    calls: UnboundedSender<Call>,
    capabilities: &'static [&'static str],
    mood: Mood,
    next_id: AtomicU32,
}

/// How the desktop behaves.
#[derive(Clone)]
enum Mood {
    /// It takes this long to show a popup.
    Works(Duration),
    /// It takes every call and answers each only when it gets a permit.
    Hangs(Arc<Semaphore>),
    Refuses,
}

const FAST: Mood = Mood::Works(Duration::ZERO);

impl Mood {
    async fn answer(&self) -> zbus::fdo::Result<()> {
        match self {
            Self::Works(delay) => time::sleep(*delay).await,
            Self::Hangs(permits) => drop(permits.acquire().await.map(|permit| permit.forget())),
            Self::Refuses => return Err(zbus::fdo::Error::LimitsExceeded("Too many".into())),
        }
        Ok(())
    }
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Fake {
    async fn get_capabilities(&self) -> Vec<&str> {
        if let Mood::Hangs(_) = self.mood {
            let _ = self.mood.answer().await;
        }
        self.capabilities.to_vec()
    }

    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        _expire_timeout: i32,
    ) -> zbus::fdo::Result<u32> {
        let text = |key| hints.get(key).and_then(|value| <&str>::try_from(value).ok()).map(str::to_owned);
        let id = if replaces_id == 0 { self.next_id.fetch_add(1, Ordering::Relaxed) } else { replaces_id };
        let _ = self.calls.send(Call::Notify(Shown {
            id,
            replaces: replaces_id,
            name: app_name,
            icon: app_icon,
            summary,
            body,
            actions,
            desktop_entry: text("desktop-entry"),
            image: text("image-path"),
        }));
        self.mood.answer().await?;
        Ok(id)
    }

    fn close_notification(&self, id: u32) {
        let _ = self.calls.send(Call::Close(id));
    }
}

/// A bus of its own, so that nothing ever reaches the real desktop.
struct Bus {
    home: TempDir,
    address: String,
    _daemon: Child,
    notifications: Notifications,
    launches: UnboundedReceiver<(Launch, Option<String>)>,
    replies: UnboundedReceiver<(String, String)>,
    session: JoinHandle<Result<()>>,
}

impl Bus {
    async fn start() -> Result<Self> {
        let home = tempdir()?;
        let config = home.path().join("bus.conf");
        std::fs::write(
            &config,
            format!(
                "<busconfig><type>session</type><listen>unix:path={}/bus</listen><policy context=\"default\">\
                 <allow send_destination=\"*\"/><allow receive_sender=\"*\"/><allow own=\"*\"/></policy></busconfig>",
                home.path().display()
            ),
        )?;
        let mut daemon = Command::new("dbus-daemon")
            .args(["--nofork", "--nopidfile", "--print-address=1"])
            .arg(format!("--config-file={}", config.display()))
            .env_clear()
            .env("HOME", home.path())
            .env("XDG_RUNTIME_DIR", home.path())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdout = daemon.stdout.take().unwrap();
        let address = time::timeout(Duration::from_secs(5), BufReader::new(stdout).lines().next_line()).await??;
        let address = address.unwrap();
        let connection = Builder::address(address.as_str())?.build().await?;
        let notifications = Notifications::new(home.path().into(), Change::new())?;
        let (launched, launches) = unbounded_channel();
        let (replied, replies) = unbounded_channel();
        let worker = notifications.clone();
        let session = tokio::spawn(async move {
            let on_reply = move |key, text| drop(replied.send((key, text)));
            let on_launch = move |launch, token| drop(launched.send((launch, token)));
            tokio::select! {
                result = worker.desktop_session(&connection, on_reply, on_launch) => result,
                _ = async {
                    let icons = worker.inner.icon_receiver.lock().unwrap().take();
                    worker.cache_icons(icons.unwrap()).await;
                } => Ok(()),
            }
        });
        Ok(Self { home, address, _daemon: daemon, notifications, launches, replies, session })
    }

    async fn desktop(
        &self,
        capabilities: &'static [&'static str],
        next_id: u32,
        mood: Mood,
    ) -> Result<(Connection, UnboundedReceiver<Call>)> {
        let (calls, called) = unbounded_channel();
        let fake = Fake { calls, capabilities, mood, next_id: AtomicU32::new(next_id) };
        let service = Builder::address(self.address.as_str())?.name(IFACE)?.serve_at(PATH, fake)?.build().await?;
        Ok((service, called))
    }
}

async fn next<T>(receiver: &mut UnboundedReceiver<T>) -> T {
    time::timeout(Duration::from_secs(5), receiver.recv()).await.unwrap().unwrap()
}

async fn shown(calls: &mut UnboundedReceiver<Call>) -> Shown {
    match next(calls).await {
        Call::Notify(shown) => shown,
        Call::Close(id) => panic!("closed {id} instead of showing something"),
    }
}

async fn quiet(calls: &mut UnboundedReceiver<Call>) {
    let call = time::timeout(Duration::from_millis(150), calls.recv()).await;
    assert!(call.is_err(), "unexpected {call:?}");
}

async fn signal(service: &Connection, name: &str, id: u32, payload: &str) -> Result<()> {
    Ok(service.emit_signal(None::<&str>, PATH, IFACE, name, &(id, payload)).await?)
}

#[tokio::test]
async fn popups_come_from_linkable_and_follow_the_phone_and_the_desktop() -> Result<()> {
    let mut bus = Bus::start().await?;
    let notifications = bus.notifications.clone();
    // The desktop is not up yet. The popup waits for it.
    notifications.post("phone", post("missed", false))?;
    notifications.post("phone", post("new", true))?;
    let (service, mut calls) = bus.desktop(&["actions", "body-markup"], 10, FAST).await?;
    let popup = shown(&mut calls).await;
    assert_eq!((popup.id, popup.replaces), (10, 0));
    assert_eq!((popup.name.as_str(), popup.icon.as_str()), ("Linkable", APP_ID));
    assert_eq!(popup.desktop_entry.as_deref(), Some(APP_ID));
    assert_eq!(popup.summary, "WhatsApp · Mom");
    assert_eq!(popup.body, "&lt;hello&gt; &amp; goodbye");
    assert_eq!(popup.actions, ["default", "", "reply", "Reply"]);
    assert!(popup.image.is_none());

    let local_key = notifications.snapshot()[0].key.clone();
    signal(&service, "ActivationToken", 10, "activation-token").await?;
    signal(&service, "ActionInvoked", 10, "reply").await?;
    assert_eq!(next(&mut bus.launches).await, (Launch::Reply(local_key), Some("activation-token".into())));
    signal(&service, "ActionInvoked", 10, "default").await?;
    assert_eq!(next(&mut bus.launches).await, (Launch::Recent, None));

    // A second message in the same chat takes the place of the first. A repeated one does nothing.
    let group =
        NotifPost { conversation: Some("Family".into()), title: "Family: Mom".into(), ..text("new", "Mom: hi") };
    notifications.post("phone", group.clone())?;
    let popup = shown(&mut calls).await;
    assert_eq!((popup.id, popup.replaces, popup.summary.as_str()), (10, 10, "WhatsApp · Family"));
    notifications.post("phone", group)?;
    quiet(&mut calls).await;

    // The desktop restarts, with other abilities.
    service.release_name(IFACE).await?;
    let (service, mut calls) = bus.desktop(&["actions", "inline-reply"], 20, FAST).await?;
    let popup = shown(&mut calls).await;
    assert_eq!((popup.id, popup.replaces, popup.body.as_str()), (20, 0, "Mom: hi"));
    assert_eq!(popup.actions, ["default", "", "inline-reply", "Reply"]);
    signal(&service, "NotificationReplied", 20, "Yes").await?;
    assert_eq!(next(&mut bus.replies).await, (notifications.snapshot()[0].key.clone(), "Yes".into()));
    // Without markup support, nothing is escaped.
    notifications.post("phone", post("plain", true))?;
    assert_eq!(shown(&mut calls).await.body, "<hello> & goodbye");

    notifications.remove("phone", "new");
    assert!(matches!(next(&mut calls).await, Call::Close(20)));
    notifications.revoke("phone");
    assert!(matches!(next(&mut calls).await, Call::Close(21)));

    // The user closes a popup. It does not come back.
    notifications.post("phone", text("closed", "bye"))?;
    let popup = shown(&mut calls).await;
    service.emit_signal(None::<&str>, PATH, IFACE, "NotificationClosed", &(popup.id, 2u32)).await?;
    time::timeout(Duration::from_secs(2), async {
        while !notifications.state().popups.is_empty() {
            time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    notifications.reply_failed("The phone is not connected.");
    let popup = shown(&mut calls).await;
    assert_eq!((popup.summary.as_str(), popup.replaces), ("Reply not sent", 0));
    assert!(!bus.session.is_finished());
    Ok(())
}

#[tokio::test]
async fn files_share_a_popup() -> Result<()> {
    let mut bus = Bus::start().await?;
    let (service, mut calls) = bus.desktop(&["actions", "body-markup"], 1, FAST).await?;
    let folder = bus.home.path().join("Downloads/Linkable");
    std::fs::create_dir_all(&folder)?;
    let file = |name: &str| {
        let path = folder.join(name);
        std::fs::write(&path, b"\xFF\xD8\xFF\xE0").unwrap();
        path
    };
    bus.notifications.file("phone", "Pixel 8", file("IMG_2041.jpg"));
    let popup = shown(&mut calls).await;
    assert_eq!(
        (popup.summary.as_str(), popup.body.as_str()),
        ("IMG_2041.jpg from Pixel 8", "Saved in Downloads/Linkable")
    );
    assert_eq!(popup.actions, ["default", "", "open", "Open", "folder", "Show in folder"]);
    signal(&service, "ActionInvoked", popup.id, "open").await?;
    assert_eq!(next(&mut bus.launches).await, (Launch::Open(file("IMG_2041.jpg")), None));
    signal(&service, "ActionInvoked", popup.id, "folder").await?;
    assert_eq!(next(&mut bus.launches).await, (Launch::ShowInFolder(vec![file("IMG_2041.jpg")]), None));

    for index in 0..4 {
        bus.notifications.file("phone", "Pixel 8", file(&format!("{index}.jpg")));
    }
    bus.notifications.file("tablet", "Tab", file("<b>.txt"));
    let popups = [shown(&mut calls).await, shown(&mut calls).await];
    let texts = popups.each_ref().map(|popup| (popup.summary.as_str(), popup.replaces));
    assert_eq!(texts, [("5 files from Pixel 8", popup.id), ("<b>.txt from Tab", 0)]);
    quiet(&mut calls).await;
    signal(&service, "ActionInvoked", popup.id, "default").await?;
    assert!(matches!(next(&mut bus.launches).await, (Launch::ShowInFolder(files), None) if files.len() == 5));

    // A program can be found, but not started from here, whatever the desktop says was clicked.
    let program = file("holiday.desktop");
    bus.notifications.file("laptop", "Old", program.clone());
    let popup = shown(&mut calls).await;
    assert_eq!(popup.actions, ["default", "", "folder", "Show in folder"]);
    signal(&service, "ActionInvoked", popup.id, "open").await?;
    signal(&service, "ActionInvoked", popup.id, "default").await?;
    assert_eq!(next(&mut bus.launches).await, (Launch::ShowInFolder(vec![program]), None));
    Ok(())
}

/// A desktop that needs its time must neither hold up the phones nor see anything twice.
#[tokio::test]
async fn a_burst_on_a_slow_desktop_is_shown_once_and_in_order() -> Result<()> {
    let bus = Bus::start().await?;
    let (_service, mut calls) = bus.desktop(&["actions"], 1, Mood::Works(Duration::from_millis(20))).await?;
    let (hash, encoded) = picture(16, 16)?;
    let started = Instant::now();
    for index in 0..25 {
        let with_icon = NotifPost { icon: Some(hash.clone()), icon_png: Some(encoded.clone()), ..text("", "hi") };
        bus.notifications
            .post("phone", NotifPost { key: format!("chat-{index:02}"), title: index.to_string(), ..with_icon })?;
    }
    assert!(started.elapsed() < Duration::from_millis(500), "posting waited for the desktop");
    for index in 0..25 {
        let popup = shown(&mut calls).await;
        assert_eq!((popup.replaces, popup.summary), (0, format!("WhatsApp · {index}")));
        assert!(popup.image.unwrap().ends_with(&format!("{hash}.png")));
    }
    quiet(&mut calls).await;
    assert_eq!(bus.notifications.icons(), [hash]);
    Ok(())
}

/// It takes the calls and does not answer. The phones must not notice, and nothing may appear that is not allowed by then.
#[tokio::test]
async fn a_desktop_that_hangs_shows_nothing_that_is_not_wanted_any_more() -> Result<()> {
    let bus = Bus::start().await?;
    let permits = Arc::new(Semaphore::new(1));
    let (_service, mut calls) = bus.desktop(&["body-markup"], 1, Mood::Hangs(permits.clone())).await?;
    let notifications = &bus.notifications;
    for withdraw in [
        // The permission is off, the phone is paired again, or it is removed: they all end here.
        |notifications: &Notifications| notifications.revoke("phone"),
        |notifications: &Notifications| notifications.forget_phone("phone"),
        |notifications: &Notifications| notifications.remove("phone", "first"),
        |notifications: &Notifications| notifications.clear(),
        // It is older than a minute.
        |notifications: &Notifications| {
            notifications.state().popups.values_mut().for_each(|popup| popup.received_at -= POPUP_TTL)
        },
    ] {
        let started = Instant::now();
        notifications.post("phone", text("first", &format!("{:?}", Instant::now())))?;
        let asked = shown(&mut calls).await;
        notifications.post("phone", text("second", "waits behind it"))?;
        assert!(started.elapsed() < Duration::from_secs(1));
        quiet(&mut calls).await;
        withdraw(notifications);
        notifications.revoke("phone");
        // Now the desktop shows the first one after all.
        permits.add_permits(1);
        assert!(matches!(next(&mut calls).await, Call::Close(id) if id == asked.id));
        quiet(&mut calls).await;
        notifications.forget_phone("phone");
    }

    // What is still wanted stays, although it took long.
    notifications.post("phone", text("chat", "one"))?;
    let popup = shown(&mut calls).await;
    notifications.post("phone", text("chat", "two"))?;
    permits.add_permits(1);
    assert_eq!((shown(&mut calls).await.replaces, popup.body.as_str()), (popup.id, "one"));
    permits.add_permits(1);
    quiet(&mut calls).await;
    Ok(())
}

#[tokio::test]
async fn a_desktop_that_refuses_is_asked_once_for_each_popup() -> Result<()> {
    let bus = Bus::start().await?;
    let (service, mut calls) = bus.desktop(&[], 1, Mood::Refuses).await?;
    for key in ["a", "b"] {
        bus.notifications.post("phone", post(key, true))?;
        assert_eq!(shown(&mut calls).await.replaces, 0);
    }
    quiet(&mut calls).await;
    assert!(bus.notifications.snapshot().iter().all(|entry| entry.missed));
    // It is replaced by one that works. Nothing old comes up.
    service.release_name(IFACE).await?;
    let (_service, mut calls) = bus.desktop(&[], 1, FAST).await?;
    bus.notifications.post("phone", text("c", "new"))?;
    assert_eq!(shown(&mut calls).await.body, "new");
    quiet(&mut calls).await;
    Ok(())
}

/// Until the desktop has said what it can do, a phone's text could be taken for markup.
#[tokio::test]
async fn nothing_is_shown_before_the_desktop_has_said_what_it_can_do() -> Result<()> {
    let bus = Bus::start().await?;
    let permits = Arc::new(Semaphore::new(0));
    let (_service, mut calls) = bus.desktop(&["body-markup"], 1, Mood::Hangs(permits.clone())).await?;
    bus.notifications.post("phone", post("chat", true))?;
    quiet(&mut calls).await;
    permits.add_permits(2);
    assert_eq!(shown(&mut calls).await.body, "&lt;hello&gt; &amp; goodbye");
    Ok(())
}

/// A window that was open during a restart must not send its answer to another chat.
#[test]
fn names_of_items_and_chats_are_never_used_again() -> Result<()> {
    let dir = tempdir()?;
    let run = || -> Result<_> {
        let notifications = Notifications::new(dir.path().into(), Change::new())?;
        for (phone, key, words) in [("a", "chat", "1"), ("a", "chat", "2"), ("a", "other", "1"), ("b", "chat", "1")] {
            notifications.post(phone, text(key, words))?;
        }
        Ok(notifications)
    };
    let (first, second) = (run()?, run()?);
    let recent = [first.snapshot(), second.snapshot()].concat();
    let mut keys: Vec<_> = recent.iter().map(|item| &item.key).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 8);
    let chats: Vec<_> = recent.iter().map(|item| item.chat.as_str()).collect();
    assert_eq!((chats[2], chats[6]), (chats[3], chats[7]), "one chat has one name");
    let different: HashSet<_> = chats.iter().collect();
    assert_eq!(different.len(), 6);
    assert!(chats.iter().all(|chat| !chat.contains("chat")));
    for item in second.snapshot().iter().filter(|item| item.can_reply) {
        assert!(first.reply(&item.key, "Yes".into()).is_err());
        assert_eq!(second.reply(&item.key, "Yes".into())?.0, item.phone);
    }
    Ok(())
}
