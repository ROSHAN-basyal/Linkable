#![allow(clippy::unwrap_used)]

use super::*;
use lk_proto::kind;
use lk_proto::msg::{AlertKind, Owner, PhoneAttach, TermKind};
use std::sync::atomic::{AtomicU64, Ordering};
use tempfile::tempdir;
use tokio::{io, net::UnixListener};

struct TestClock {
    elapsed_ms: AtomicU64,
    start: time::Instant,
}

impl Default for TestClock {
    fn default() -> Self {
        Self { elapsed_ms: AtomicU64::new(0), start: time::Instant::now() }
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.elapsed_ms.load(Ordering::Relaxed)
    }

    fn now(&self) -> time::Instant {
        self.start + Duration::from_millis(self.now_ms())
    }
}

fn info(id: &str) -> TermInfo {
    TermInfo {
        id: id.into(),
        title: "Project".into(),
        cwd: "/tmp/project".into(),
        program: "make".into(),
        kind: TermKind::Program,
        created: 0,
        cols: 80,
        rows: 24,
        pc_open: true,
        busy: true,
        attention: false,
        dark: Some(true),
    }
}

fn allow(effect: &mut dyn FnMut()) -> bool {
    effect();
    true
}

async fn until(mut condition: impl FnMut() -> bool) -> Result<()> {
    time::timeout(Duration::from_secs(2), async {
        while !condition() {
            time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn observer_recovers_hosts_publishes_changes_and_tracks_alerts() -> Result<()> {
    let dir = tempdir()?;
    let clock = Arc::new(TestClock::default());
    let terms = Terms::new(dir.path().into(), Change::new(), clock.clone());
    let listener = UnixListener::bind(dir.path().join("make1.sock"))?;
    let task = tokio::spawn({
        let terms = terms.clone();
        async move { terms.run().await }
    });

    time::timeout(Duration::from_secs(3), async {
        let (mut host, _) = listener.accept().await?;
        assert!(matches!(
            aio::read(&mut host).await?.parse::<ToHost>()?,
            ToHost::Attach { viewer: ViewerKind::Observer, .. }
        ));
        let meta = FromHost::Meta { info: info("make1"), pc_typed_ago_ms: None, pc_input: None, private: false };
        aio::write(&mut host, &Frame::json(&meta)?).await?;
        until(|| terms.snapshot() == [info("make1")]).await?;

        let alert =
            FromHost::Alert { kind: AlertKind::Finished, title: "make finished".into(), body: "".into(), time: 0 };
        aio::write(&mut host, &Frame::json(&alert)?).await?;
        until(|| terms.snapshot().len() == 1 && terms.state().terms["make1"].alert.is_some()).await?;
        // What each connection of a phone has sent already.
        let (mut a, mut b) = (HashMap::new(), HashMap::new());
        let alerts = terms.alert_messages("phone-a", &mut a);
        let [Control::TermAlert { id, term, .. }] = alerts.as_slice() else { bail!("Expected one alert") };
        assert_eq!(term, "make1");
        assert!(terms.alert_messages("phone-a", &mut a).is_empty(), "once per connection");
        assert_eq!(terms.alert_messages("phone-a", &mut HashMap::new()), alerts, "again until it is acknowledged");
        terms.ack("phone-a", id);
        assert!(terms.alert_messages("phone-a", &mut HashMap::new()).is_empty());
        assert_eq!(terms.alert_messages("phone-b", &mut b), alerts);
        // A phone that comes much later is not told about it any more.
        clock.elapsed_ms.store(ALERT_TTL.as_millis() as u64, Ordering::Relaxed);
        assert!(terms.alert_messages("phone-c", &mut HashMap::new()).is_empty());

        // Phone A is away when the alert is settled. It hears about that when it comes back, once.
        aio::write(&mut host, &Frame::json(&FromHost::AlertClear)?).await?;
        until(|| terms.state().terms["make1"].alert.is_none()).await?;
        let clear = [Control::TermAlertClear { term: term.clone() }];
        let mut a = HashMap::new();
        assert_eq!(terms.alert_messages("phone-a", &mut a), clear);
        assert!(terms.alert_messages("phone-a", &mut a).is_empty());
        assert_eq!(terms.alert_messages("phone-b", &mut b), clear);
        assert!(terms.alert_messages("phone-c", &mut HashMap::new()).is_empty(), "it never showed the alert");

        // The same happens when the terminal ends, unless the phone was unpaired in between.
        let again = FromHost::Alert { kind: AlertKind::Bell, title: "".into(), body: "".into(), time: clock.now_ms() };
        aio::write(&mut host, &Frame::json(&again)?).await?;
        until(|| terms.alert_messages("phone-a", &mut a).len() == 1).await?;
        assert_eq!(terms.alert_messages("phone-b", &mut b).len(), 1);
        terms.forget_phone("phone-b");

        aio::write(&mut host, &Frame::json(&FromHost::Exit { code: 0 })?).await?;
        until(|| terms.snapshot().is_empty()).await?;
        assert_eq!(terms.alert_messages("phone-a", &mut a).len(), 1);
        assert!(terms.alert_messages("phone-b", &mut HashMap::new()).is_empty());
        Result::<()>::Ok(())
    })
    .await??;
    task.abort();
    Ok(())
}

#[tokio::test]
async fn bridge_interleaves_frames_and_rejects_invalid_phone_messages() -> Result<()> {
    let dir = tempdir()?;
    let listener = UnixListener::bind(dir.path().join("term1.sock"))?;
    let terms = Terms::new(dir.path().into(), Change::new(), Arc::new(TestClock::default()));
    let (mut phone, mut daemon) = io::duplex(64);
    time::timeout(Duration::from_secs(3), async {
        let drive = async {
            let attach = PhoneAttach::Attach { term: "term1".into(), cols: 40, rows: 20 };
            aio::write(&mut phone, &Frame::json(&attach)?).await?;
            let (mut host, _) = listener.accept().await?;
            assert_eq!(
                aio::read(&mut host).await?.parse::<ToHost>()?,
                ToHost::Attach { viewer: ViewerKind::Phone, cols: 40, rows: 20 }
            );

            let size = Frame::json(&FromHost::Size { cols: 40, rows: 20, owner: Owner::You })?;
            aio::write(&mut host, &size).await?;
            assert_eq!(aio::read(&mut phone).await?, size);
            let snapshot = Frame::new(kind::SNAPSHOT, vec![0, 40, 0, 20, b'x']);
            aio::write(&mut host, &snapshot).await?;
            assert_eq!(aio::read(&mut phone).await?, snapshot);
            let output = Frame::new(kind::OUTPUT, vec![b'x'; 128]);
            aio::write(&mut host, &output).await?;
            for (asked, given) in [((40, 10), (40, 10)), ((1, 0), (10, 3)), ((u16::MAX, u16::MAX), (500, 300))] {
                let resize = |(cols, rows)| Frame::json(&ToHost::Resize { cols, rows });
                aio::write(&mut phone, &resize(asked)?).await?;
                assert_eq!(aio::read(&mut host).await?, resize(given)?);
            }
            // Extra fields go no further.
            let ack = br#"{"t":"resize","cols":40,"rows":10,"pc":true}"#;
            aio::write(&mut phone, &Frame::new(kind::JSON, ack.to_vec())).await?;
            assert_eq!(aio::read(&mut host).await?, Frame::json(&ToHost::Resize { cols: 40, rows: 10 })?);
            let input = Frame::new(kind::INPUT, vec![b'a']);
            aio::write(&mut phone, &input).await?;
            assert_eq!(aio::read(&mut host).await?, input);
            assert_eq!(aio::read(&mut phone).await?, output);

            aio::write(&mut phone, &Frame::new(kind::JSON, br#"{"t":"future"}"#.to_vec())).await?;
            aio::write(&mut phone, &Frame::new(kind::DATA, vec![b'a'])).await?;
            // The host stays: it is the phone that ends this.
            Result::<_>::Ok(host)
        };
        let (served, host) = tokio::join!(terms.serve(&mut daemon, &allow), drive);
        assert_eq!(served.unwrap_err().to_string(), crate::wire::bad_request().to_string());
        host.map(drop)
    })
    .await?
}

#[tokio::test]
async fn input_stops_in_the_middle_of_a_frame_when_the_permission_goes() -> Result<()> {
    let (host, mut inside) = UnixStream::pair()?;
    let allowed = std::sync::atomic::AtomicBool::new(true);
    let fence = |effect: &mut dyn FnMut()| {
        let allowed = allowed.load(Ordering::Relaxed);
        if allowed {
            effect();
        }
        allowed
    };
    let input = Frame::new(kind::INPUT, vec![b'x'; lk_proto::MAX_PAYLOAD]);
    let mut write = std::pin::pin!(bridge::write_fenced(&host, &input, &fence));
    // The host is slow, so the frame is larger than what fits in between.
    assert!(time::timeout(Duration::from_millis(50), &mut write).await.is_err());
    allowed.store(false, Ordering::Relaxed);
    let read = async {
        let mut bytes = vec![0; 64 * 1024];
        let mut total = 0;
        while let Ok(Ok(count @ 1..)) =
            time::timeout(Duration::from_millis(100), io::AsyncReadExt::read(&mut inside, &mut bytes)).await
        {
            total += count;
        }
        total
    };
    let (written, received) = tokio::join!(write, read);
    assert!(!written?);
    assert!(received < lk_proto::MAX_PAYLOAD, "the host has only part of a frame, which it never acts on");
    Ok(())
}

#[tokio::test]
async fn oversized_snapshots_and_foreign_terminals_end_the_view() -> Result<()> {
    let mut part = vec![0x80, 40, 0, 20];
    part.resize(lk_proto::MAX_PAYLOAD, b' ');
    let foreign =
        Frame::json(&FromHost::Meta { info: info("other"), pc_typed_ago_ms: None, pc_input: None, private: false })?;
    for frames in
        [vec![Frame::new(kind::SNAPSHOT, part); 9], vec![foreign], vec![Frame::new(kind::SNAPSHOT, vec![0; 4])]]
    {
        let dir = tempdir()?;
        let listener = UnixListener::bind(dir.path().join("term1.sock"))?;
        let terms = Terms::new(dir.path().into(), Change::new(), Arc::new(TestClock::default()));
        let (mut phone, mut daemon) = io::duplex(64 * 1024);
        let drive = async {
            let attach = PhoneAttach::Attach { term: "term1".into(), cols: 40, rows: 20 };
            aio::write(&mut phone, &Frame::json(&attach)?).await?;
            let (mut host, _) = listener.accept().await?;
            let send = async {
                for frame in &frames {
                    let _ = aio::write(&mut host, frame).await;
                }
            };
            let receive = async { while aio::read(&mut phone).await.is_ok() {} };
            tokio::select! {
                _ = async { tokio::join!(send, receive) } => {}
                _ = time::sleep(Duration::from_secs(5)) => {}
            }
            Result::<()>::Ok(())
        };
        let served = async {
            let result = terms.serve(&mut daemon, &allow).await;
            drop(daemon);
            result
        };
        let (served, driven) = tokio::join!(served, drive);
        assert!(served.is_err());
        driven?;
    }
    Ok(())
}

#[tokio::test]
async fn end_passes_command_and_waits_for_host_exit() -> Result<()> {
    let dir = tempdir()?;
    let listener = UnixListener::bind(dir.path().join("term1.sock"))?;
    let terms = Terms::new(dir.path().into(), Change::new(), Arc::new(TestClock::default()));
    time::timeout(Duration::from_secs(3), async {
        let host = async {
            let (mut host, _) = listener.accept().await?;
            assert!(matches!(aio::read(&mut host).await?.parse::<ToHost>()?, ToHost::Attach { .. }));
            assert_eq!(aio::read(&mut host).await?.parse::<ToHost>()?, ToHost::End { shared_only: false });
            aio::write(&mut host, &Frame::json(&FromHost::Exit { code: 0 })?).await?;
            Ok(())
        };
        tokio::try_join!(terms.end("term1"), host)
    })
    .await??;
    assert!(terms.add("../../../x").is_err());
    Ok(())
}
