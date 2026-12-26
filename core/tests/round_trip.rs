//! Opt in to an isolated real-service check with two temporary identities.
//! No system clipboard or existing pairing state is accessed.
use std::{cell::RefCell, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};
use weclipsync_core::{Clip, Clipboard, ClipboardError, Command, Pairing, Policy, Status, run};

#[derive(Clone, Default)]
struct MemoryBoard(std::rc::Rc<RefCell<(u64, Option<Clip>)>>);

impl Clipboard for MemoryBoard {
    fn revision(&self) -> u64 {
        self.0.borrow().0
    }

    fn read(&self, _: &Policy) -> Result<Option<Clip>, ClipboardError> {
        Ok(self.0.borrow().1.as_ref().map(|clip| match clip {
            Clip::Text(text) => Clip::Text(text.clone()),
            Clip::Image(bytes) => Clip::Image(bytes.clone()),
        }))
    }

    fn write(&self, value: Clip) -> Result<(), ClipboardError> {
        let mut board = self.0.borrow_mut();
        board.0 += 1;
        board.1 = Some(value);
        Ok(())
    }
}

async fn until(
    rx: &mut mpsc::UnboundedReceiver<Status>,
    condition: impl Fn(&Status) -> bool,
) -> Status {
    timeout(Duration::from_secs(50), async {
        while let Some(status) = rx.recv().await {
            if let Some(error) = &status.error {
                panic!("service check failed: {error}");
            }
            if condition(&status) {
                return status;
            }
        }
        panic!("worker stopped before delivery")
    })
    .await
    .expect("service check timed out")
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "uses two temporary WeType identities and synthetic data on the network"]
async fn paired_sync() {
    let root = tempfile::tempdir().unwrap();
    let first = MemoryBoard::default();
    let second = MemoryBoard::default();
    let (left, left_commands) = mpsc::unbounded_channel();
    let (right, right_commands) = mpsc::unbounded_channel();
    let (first_status, mut a) = mpsc::unbounded_channel();
    let (second_status, mut b) = mpsc::unbounded_channel();
    let (_policy, settings) = watch::channel(Policy::default());
    let left_task = run(
        root.path().join("a"),
        "WeClipSync test A".into(),
        first.clone(),
        left_commands,
        settings.clone(),
        |s| {
            let _ = first_status.send(s);
        },
    );
    let right_task = run(
        root.path().join("b"),
        "WeClipSync test B".into(),
        second.clone(),
        right_commands,
        settings,
        |s| {
            let _ = second_status.send(s);
        },
    );
    let scenario = async {
        left.send(Command::Issue).unwrap();
        let status = until(&mut a, |s| matches!(s.pairing, Pairing::Issued { .. })).await;
        let Pairing::Issued { code } = status.pairing else {
            unreachable!()
        };
        right.send(Command::Join(code)).unwrap();
        until(&mut b, |s| matches!(s.pairing, Pairing::Joining)).await;
        until(
            &mut a,
            |s| matches!(&s.pairing, Pairing::Confirm { peer } if peer == "WeClipSync test B"),
        )
        .await;
        left.send(Command::Confirm).unwrap();
        until(&mut b, |s| {
            s.peers.iter().any(|name| name == "WeClipSync test A")
        })
        .await;
        until(&mut a, |s| {
            s.peers.iter().any(|name| name == "WeClipSync test B")
        })
        .await;
        first
            .write(Clip::Text("WeClipSync 测试 🐾".into()))
            .unwrap();
        until(&mut b, |s| s.activity.starts_with("已接收")).await;
        assert!(
            matches!(second.read(&Policy::default()).unwrap(), Some(Clip::Text(value)) if value == "WeClipSync 测试 🐾")
        );
        // One grayscale pixel with alpha.
        let pixel = vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 4, 0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15,
            0, 1, 5, 1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ];
        second.write(Clip::Image(pixel.clone())).unwrap();
        until(&mut a, |s| s.activity.starts_with("已接收")).await;
        assert!(
            matches!(first.read(&Policy::default()).unwrap(), Some(Clip::Image(bytes)) if bytes == pixel)
        );
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!((first.revision(), second.revision()), (2, 2));
        left.send(Command::Stop).unwrap();
        right.send(Command::Stop).unwrap();
    };
    tokio::join!(left_task, right_task, scenario);
}
