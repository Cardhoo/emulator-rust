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
