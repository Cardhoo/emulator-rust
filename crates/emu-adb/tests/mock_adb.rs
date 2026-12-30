use std::time::Duration;

use emu_adb::{AdbClient, AdbError, AdbPacket, A_AUTH, A_CLSE, A_CNXN, A_OKAY, A_OPEN, A_VERSION};
use tokio::net::TcpListener;

#[tokio::test]
async fn mock_adb_shell_and_getprop() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();

        let cnxn = AdbPacket::read_from(&mut sock).await.unwrap();
        assert_eq!(cnxn.command, A_CNXN);
        AdbPacket::cnxn("device::ro.product.model=AOSP-x86_64")
            .write_to(&mut sock)
            .await
            .unwrap();

        for expected_resp in ["14\n", "Linux localhost 6.1\n"] {
            let open = AdbPacket::read_from(&mut sock).await.unwrap();
            assert_eq!(open.command, A_OPEN);
            let local_id = open.arg0;
            let remote_id = 100;

            AdbPacket::okay(remote_id, local_id)
                .write_to(&mut sock)
                .await
                .unwrap();

            AdbPacket::wrte(remote_id, local_id, expected_resp.as_bytes().to_vec())
                .write_to(&mut sock)
                .await
                .unwrap();

            let ack = AdbPacket::read_from(&mut sock).await.unwrap();
            assert_eq!(ack.command, A_OKAY);
            assert_eq!(ack.arg0, local_id);
            assert_eq!(ack.arg1, remote_id);

            AdbPacket::clse(remote_id, local_id)
                .write_to(&mut sock)
                .await
                .unwrap();

            let client_close = AdbPacket::read_from(&mut sock).await.unwrap();
            assert_eq!(client_close.command, A_CLSE);
        }
    });

    let mut client = AdbClient::connect_with_timeout(&addr.to_string(), Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(client.banner(), "device::ro.product.model=AOSP-x86_64");

    let version = client.getprop("ro.build.version.release").await.unwrap();
    assert_eq!(version, "14");

    let uname = client.shell("uname -a").await.unwrap();
    assert_eq!(uname, "Linux localhost 6.1\n");

    server.await.unwrap();
}

#[tokio::test]
async fn mock_adb_reports_auth_required() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let _cnxn = AdbPacket::read_from(&mut sock).await.unwrap();
        AdbPacket::new(A_AUTH, 1, A_VERSION, vec![0xAA; 20])
            .write_to(&mut sock)
            .await
            .unwrap();
    });

    let err = AdbClient::connect_with_timeout(&addr.to_string(), Duration::from_secs(3))
        .await
        .unwrap_err();
    assert!(matches!(err, AdbError::AuthRequired));

    server.await.unwrap();
}

#[tokio::test]
async fn mock_adb_sync_push_install_and_launch() {
    use emu_adb::A_WRTE;
    use std::io::Write;

    let tmp = std::env::temp_dir().join("emu_adb_test_sample.apk");
    {
        let mut f = std::fs::File::create(&tmp).unwrap();
        f.write_all(b"fake-apk-bytes").unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let _cnxn = AdbPacket::read_from(&mut sock).await.unwrap();
        AdbPacket::cnxn("device::test")
            .write_to(&mut sock)
            .await
            .unwrap();

        // 1. sync: stream
        let open_sync = AdbPacket::read_from(&mut sock).await.unwrap();
        assert_eq!(open_sync.command, A_OPEN);
        let lid = open_sync.arg0;
        let rid = 200;
        AdbPacket::okay(rid, lid).write_to(&mut sock).await.unwrap();

        // SEND, DATA, DONE
        let mut got_send = false;
        let mut got_data = Vec::new();
        for _ in 0..3 {
            let wrte = AdbPacket::read_from(&mut sock).await.unwrap();
            assert_eq!(wrte.command, A_WRTE);
            if wrte.data.starts_with(b"SEND") {
                got_send = true;
            } else if wrte.data.starts_with(b"DATA") {
                got_data.extend_from_slice(&wrte.data[8..]);
            }
            AdbPacket::okay(rid, lid).write_to(&mut sock).await.unwrap();
        }
        assert!(got_send);
        assert_eq!(got_data, b"fake-apk-bytes");

        let mut ok_reply = b"OKAY".to_vec();
        ok_reply.extend_from_slice(&0u32.to_le_bytes());
        AdbPacket::wrte(rid, lid, ok_reply)
            .write_to(&mut sock)
            .await
            .unwrap();
        let _ack = AdbPacket::read_from(&mut sock).await.unwrap();
        let _clse = AdbPacket::read_from(&mut sock).await.unwrap();

        // 2. pm install, rm -f, monkey launch
        for resp in ["Success\n", "", "Events injected: 1\n"] {
            let open = AdbPacket::read_from(&mut sock).await.unwrap();
            let lid = open.arg0;
            let rid = 201;
            AdbPacket::okay(rid, lid).write_to(&mut sock).await.unwrap();
            AdbPacket::wrte(rid, lid, resp.as_bytes().to_vec())
                .write_to(&mut sock)
                .await
                .unwrap();
            let _ack = AdbPacket::read_from(&mut sock).await.unwrap();
            AdbPacket::clse(rid, lid).write_to(&mut sock).await.unwrap();
            let _clse = AdbPacket::read_from(&mut sock).await.unwrap();
        }
    });

    let mut client = AdbClient::connect_with_timeout(&addr.to_string(), Duration::from_secs(3))
        .await
        .unwrap();
    let res = client.install_apk(&tmp).await.unwrap();
    assert_eq!(res, "Success");

    let launch = client.launch_package("com.example.demo").await.unwrap();
    assert!(launch.contains("Events injected: 1"));

    let _ = std::fs::remove_file(&tmp);
    server.await.unwrap();
}

#[tokio::test]
async fn mock_adb_server_lists_devices_and_runs_shell() {
    use emu_adb::AdbServerClient;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        // 1. host:devices
        let (mut s1, _) = listener.accept().await.unwrap();
        let mut hdr = [0u8; 4];
        s1.read_exact(&mut hdr).await.unwrap();
        let len = usize::from_str_radix(std::str::from_utf8(&hdr).unwrap(), 16).unwrap();
        let mut cmd = vec![0u8; len];
        s1.read_exact(&mut cmd).await.unwrap();
        assert_eq!(&cmd, b"host:devices");
        let list = "emulator-5554\tdevice\n";
        let reply = format!("OKAY{:04x}{list}", list.len());
        s1.write_all(reply.as_bytes()).await.unwrap();

        // 2. host:transport-any + shell:getprop ro.build.version.release
        let (mut s2, _) = listener.accept().await.unwrap();
        for expected in [
            "host:transport-any",
            "shell:getprop ro.build.version.release",
        ] {
            let mut h = [0u8; 4];
            s2.read_exact(&mut h).await.unwrap();
            let l = usize::from_str_radix(std::str::from_utf8(&h).unwrap(), 16).unwrap();
            let mut c = vec![0u8; l];
            s2.read_exact(&mut c).await.unwrap();
            assert_eq!(std::str::from_utf8(&c).unwrap(), expected);
            s2.write_all(b"OKAY").await.unwrap();
        }
        s2.write_all(b"17\n").await.unwrap();
    });

    let client = AdbServerClient::new(addr.to_string()).with_timeout(Duration::from_secs(3));
    let devices = client.list_devices().await.unwrap();
    assert_eq!(devices, vec![("emulator-5554".to_owned(), "device".to_owned())]);

    let ver = client.getprop(None, "ro.build.version.release").await.unwrap();
    assert_eq!(ver, "17");

    server.await.unwrap();
}
