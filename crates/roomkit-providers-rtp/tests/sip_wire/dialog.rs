//! In-dialog requests from an independent UDP endpoint.
use super::{HOST, LOCAL, Peer, Result, WAIT, phone};
use aiosipua::{
    dialog::Dialog,
    sdp::{Codec, Session},
    wire::Message,
};
use roomkit::voice::{VoiceAudio, VoiceBackend, VoiceSession};
use roomkit_providers_rtp::sip::{DialOptions, SipVoiceBackend, TransferOptions};
use std::sync::Arc;
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};

async fn incoming(desk: &SipVoiceBackend, peer: &Peer) -> Result<(Dialog, Arc<VoiceSession>)> {
    let (tx, mut started) = mpsc::unbounded_channel();
    let off = desk.on_call(Arc::new(move |s| drop(tx.send(s))));
    let mut call = peer.offer("refresh", HOST)?;
    peer.send(&call.invite).await?;
    peer.response(100).await?;
    let ok = peer.response(200).await?;
    let (_, ack) = call.receive(&ok, &peer.via("ack"), false, None)?;
    peer.send(&ack.ok_or("missing ACK")?).await?;
    let session = timeout(WAIT, started.recv()).await?.ok_or("missing call")?;
    off();
    Ok((call.dialog, session))
}

fn update(peer: &Peer, dialog: &mut Dialog, ip: &str, port: u16) -> Result<Message> {
    let via = peer.via(&format!("refresh{}", dialog.local_cseq));
    let mut request = dialog.request("INVITE", &via)?;
    let sdp = Session::new(ip, "124").audio_offer(port.into(), &Codec::new(0, "PCMU", 8000), 0, 20);
    request.set_sdp(&sdp);
    Ok(request)
}

async fn verify_audio(
    desk: &SipVoiceBackend,
    session: &VoiceSession,
    socket: &UdpSocket,
) -> Result {
    desk.send_audio(session, VoiceAudio::Bytes(vec![0; 320].into()))
        .await?;
    let mut data = [0; 256];
    assert_eq!(timeout(WAIT, socket.recv(&mut data)).await??, 172);
    Ok(())
}

#[tokio::test]
async fn refresh_changes_the_peer_once_and_refuses_an_unlisted_relay() -> Result {
    let desk = phone();
    let peer = Peer::new(desk.start().await?).await?;
    let (mut dialog, session) = incoming(&desk, &peer).await?;
    assert!(
        desk.blind_transfer(&session, TARGET, TRANSFER)
            .await
            .is_err()
    );
    let media = UdpSocket::bind((LOCAL, 0)).await?;
    let port = media.local_addr()?.port();
    let request = update(&peer, &mut dialog, HOST, port)?;
    peer.send(&request).await?;
    let ok = peer.response(200).await?;
    assert!(ok.sdp()?.is_some());
    peer.send(&request).await?;
    assert_eq!(peer.response(200).await?, ok);
    peer.send(&dialog.ack(&peer.via("refresh-ack"), dialog.local_cseq))
        .await?;
    verify_audio(&desk, &session, &media).await?;

    let hold = update(&peer, &mut dialog, "0.0.0.0", port)?;
    peer.send(&hold).await?;
    peer.response(200).await?;
    peer.send(&dialog.ack(&peer.via("hold-ack"), dialog.local_cseq))
        .await?;
    verify_audio(&desk, &session, &media).await?;

    let blocked = update(&peer, &mut dialog, "192.0.2.1", port)?;
    peer.send(&blocked).await?;
    peer.response(488).await?;
    peer.send(&blocked).await?;
    peer.response(488).await?;
    verify_audio(&desk, &session, &media).await?;
    assert!(Arc::ptr_eq(
        &session,
        &desk.get_session(&session.id).ok_or("lost call")?
    ));
    desk.close().await
}

async fn outgoing(phone: &SipVoiceBackend, peer: &Peer) -> Result<(Dialog, Arc<VoiceSession>)> {
    let dial = phone.dial(
        "sip:desk@localhost",
        "sip:caller@localhost",
        peer.socket.local_addr()?,
        DialOptions::default(),
    );
    let answer = async {
        let invite = peer.receive().await?;
        let mut call = aiosipua::call::IncomingCall::new(invite, "desk")?;
        // Answer with voice only, declining the offered telephone events.
        let sdp = Session::new(HOST, "456").audio_offer(24000, &Codec::new(0, "PCMU", 8000), 0, 20);
        peer.send(&call.accept(Some(&sdp))?).await?;
        assert_eq!(peer.receive().await?.method(), Some("ACK"));
        Result::Ok(call.dialog)
    };
    tokio::try_join!(answer, dial)
}

#[tokio::test]
async fn outbound_refresh_with_no_offer_accepts_the_answer_in_the_ack() -> Result {
    let caller = phone();
    let peer = Peer::new(caller.start().await?).await?;
    let (mut dialog, session) = outgoing(&caller, &peer).await?;
    let media = UdpSocket::bind((LOCAL, 0)).await?;
    let refresh = dialog.request("INVITE", &peer.via("refresh"))?;
    let mut wrong = refresh.clone();
    wrong.set("From", "<sip:desk@localhost>;tag=wrong");
    peer.send(&wrong).await?;
    peer.response(481).await?;
    peer.send(&refresh).await?;
    let reply = peer.response(200).await?;
    assert_eq!(peer.response(200).await?, reply);
    let mut sdp = reply.sdp()?.ok_or("expected offer")?;
    assert_eq!(sdp.media("audio").ok_or("no audio")?.formats, ["0"]);
    sdp.media.first_mut().ok_or("no audio")?.port = media.local_addr()?.port().into();
    let mut ack = dialog.ack(&peer.via("ack"), dialog.local_cseq);
    ack.set_sdp(&sdp);
    peer.send(&ack).await?;
    let mut invalid = dialog.request("INVITE", &peer.via("invalid"))?;
    invalid.set_sdp(&sdp);
    invalid.body = String::from_utf8(invalid.body)?
        .replace("PCMU/8000", "PCMA/8000")
        .into_bytes();
    peer.send(&invalid).await?;
    peer.response(488).await?;
    verify_audio(&caller, &session, &media).await?;
    caller.close().await
}

const TRANSFER: TransferOptions = TransferOptions { timeout: WAIT };
const TARGET: &str = "sip:other@localhost";

fn notify(peer: &Peer, dialog: &mut Dialog, event: &str, status: u16) -> Result<Message> {
    let via = peer.via(&format!("notify{}", dialog.local_cseq));
    let mut progress = dialog.request("NOTIFY", &via)?;
    let (state, body) = aiosipua::signaling::transfer_status(status.into(), "", None);
    progress.set("Event", event);
    progress.set("Subscription-State", state);
    progress.set("Content-Type", "message/sipfrag;version=2.0");
    progress.body = body.into_bytes();
    Ok(progress)
}

#[tokio::test]
async fn only_the_final_notify_from_the_right_dialog_completes_a_transfer() -> Result {
    let caller = phone();
    let peer = Peer::new(caller.start().await?).await?;
    let (mut dialog, session) = outgoing(&caller, &peer).await?;
    for bad in ["tel:123", "sip:desk\r\nOther: foo", "sip:@", "sip:a?b=c"] {
        assert!(
            caller
                .blind_transfer(&session, bad, TRANSFER)
                .await
                .is_err()
        );
    }
    assert_eq!(
        TransferOptions::default().timeout,
        std::time::Duration::from_secs(30)
    );
    let transfer = caller.blind_transfer(&session, TARGET, TRANSFER);
    tokio::pin!(transfer);
    let refer = tokio::select! {
        result = &mut transfer => return Err(format!("early result: {result:?}").into()),
        msg = peer.receive() => msg?,
    };
    assert_eq!(refer.method(), Some("REFER"));
    assert_eq!(refer.first("refer-to"), Some("<sip:other@localhost>"));
    assert!(dialog.tags_match(&refer));
    peer.send(&dialog.response(&refer, 202, "Accepted", None))
        .await?;
    assert!(
        caller
            .blind_transfer(&session, TARGET, TRANSFER)
            .await
            .is_err()
    );
    let wrong = notify(&peer, &mut dialog, "refer;id=9999", 200)?;
    peer.send(&wrong).await?;
    peer.response(481).await?;
    let event = format!("refer;id={}", refer.sequence().ok_or("no REFER CSeq")?);
    let ringing = notify(&peer, &mut dialog, &event, 180)?;
    peer.send(&ringing).await?;
    let reply = peer.response(200).await?;
    peer.send(&ringing).await?;
    assert_eq!(peer.response(200).await?, reply);
    assert!(
        timeout(std::time::Duration::from_millis(20), &mut transfer)
            .await
            .is_err()
    );
    let final_status = notify(&peer, &mut dialog, &event, 486)?;
    peer.send(&final_status).await?;
    peer.response(200).await?;
    assert_eq!(transfer.await?, Some(486));
    assert!(caller.get_session(&session.id).is_some());
    caller.close().await
}

#[tokio::test]
async fn timeout_or_hangup_leaves_the_transfer_unconfirmed() -> Result {
    let caller = phone();
    let peer = Peer::new(caller.start().await?).await?;
    let (_, session) = outgoing(&caller, &peer).await?;
    let short = TransferOptions {
        timeout: std::time::Duration::from_millis(50),
    };
    assert_eq!(caller.blind_transfer(&session, TARGET, short).await?, None);
    assert_eq!(peer.receive().await?.method(), Some("REFER"));
    assert!(
        caller
            .blind_transfer(&session, TARGET, TRANSFER)
            .await
            .is_err()
    );
    caller.disconnect(&session).await?;
    assert_eq!(peer.receive().await?.method(), Some("BYE"));
    let (mut dialog, session) = outgoing(&caller, &peer).await?;
    let (result, ()) =
        tokio::try_join!(caller.blind_transfer(&session, TARGET, TRANSFER), async {
            assert_eq!(peer.receive().await?.method(), Some("REFER"));
            peer.send(&dialog.hangup(&peer.via("bye"))?).await?;
            peer.response(200).await?;
            Result::Ok(())
        })?;
    assert_eq!(result, None);
    assert!(caller.get_session(&session.id).is_none());
    caller.close().await
}

#[tokio::test]
async fn notify_can_precede_accepted_but_must_match_the_peer_and_dialog() -> Result {
    let caller = phone();
    let peer = Peer::new(caller.start().await?).await?;
    let (mut dialog, session) = outgoing(&caller, &peer).await?;
    let peer_response = async {
        let refer = peer.receive().await?;
        assert_eq!(peer.receive().await?, refer);
        let final_status = notify(&peer, &mut dialog, "refer", 200)?;
        let mut wrong = final_status.clone();
        wrong.set("From", "<sip:desk@localhost>;tag=wrong");
        peer.send(&wrong).await?;
        peer.response(481).await?;
        let other = Peer::new(peer.server).await?;
        let mut forged = final_status.clone();
        forged.body = b"SIP/2.0 408 Request Timeout\r\n".to_vec();
        other.send(&forged).await?;
        peer.send(&final_status).await?;
        let reply = peer.response(200).await?;
        peer.send(&final_status).await?;
        assert_eq!(peer.response(200).await?, reply);
        peer.send(&dialog.response(&refer, 202, "Accepted", None))
            .await?;
        Result::Ok(())
    };
    let (status, ()) = tokio::try_join!(
        caller.blind_transfer(&session, TARGET, TransferOptions { timeout: WAIT * 3 }),
        peer_response
    )?;
    assert_eq!(status, Some(200));
    assert!(
        caller
            .blind_transfer(&session, TARGET, TRANSFER)
            .await
            .is_err()
    );
    caller.close().await
}

#[tokio::test]
async fn refusing_refer_does_not_report_a_final_transfer_status() -> Result {
    let caller = phone();
    let peer = Peer::new(caller.start().await?).await?;
    let (mut dialog, session) = outgoing(&caller, &peer).await?;
    let peer_response = async {
        let refer = peer.receive().await?;
        peer.send(&dialog.response(&refer, 403, "Forbidden", None))
            .await?;
        peer.send(&notify(&peer, &mut dialog, "refer", 200)?)
            .await?;
        peer.response(481).await?;
        Result::Ok(())
    };
    let (status, ()) = tokio::try_join!(
        caller.blind_transfer(
            &session,
            TARGET,
            TransferOptions {
                timeout: std::time::Duration::from_millis(150)
            }
        ),
        peer_response
    )?;
    assert_eq!(status, None);
    caller.close().await
}
