async function startWebRtc(call, notice, end, active) {
  const stream = await navigator.mediaDevices.getUserMedia({audio: {channelCount: 1, echoCancellation: true}});
  if (!active()) { stream.getTracks().forEach(track => track.stop()); return; }
  call.stream = stream;
  const peer = new RTCPeerConnection();
  const player = new Audio();
  const id = crypto.randomUUID();
  const bearer = Array.from(crypto.getRandomValues(new Uint8Array(32)), b => b.toString(16).padStart(2, "0")).join("");
  async function signal(message, keepalive = false) {
    const response = await fetch("/webrtc/offer", {
      method: "POST",
      headers: {"Content-Type":"application/json", Authorization:"Bearer " + bearer},
      body: JSON.stringify({...message, webrtc_id:id}),
      keepalive,
    });
    if (!response.ok) throw new Error("WebRTC signaling failed (" + response.status + ").");
    return response.json();
  }
  let answered = false;
  call.closePeer = () => {
    peer.close();
    player.pause();
    player.srcObject = null;
    if (answered) signal({type:"hangup"}, true).catch(() => {});
  };
  peer.onconnectionstatechange = () => {
    if (active() && ["failed", "closed"].includes(peer.connectionState)) end("Disconnected");
  };
  peer.ontrack = ({track}) => {
    player.srcObject = new MediaStream([track]);
    player.play().catch(() => end("Browser blocked audio playback."));
  };
  const messages = peer.createDataChannel("text");
  messages.onmessage = ({data}) => notice(JSON.parse(data));
  messages.onclose = () => { if (active()) end("Call ended"); };
  peer.addTrack(stream.getAudioTracks()[0], stream);
  const candidates = [];
  peer.onicecandidate = ({candidate}) => {
    if (!candidate) return;
    if (answered) signal({type:"ice-candidate", candidate}).catch(() => end("Could not add ICE candidate."));
    else candidates.push(candidate);
  };
  await peer.setLocalDescription(await peer.createOffer());
  if (!active()) return;
  const answer = await signal({type:"offer", sdp:peer.localDescription.sdp});
  answered = true;
  if (!active()) { await signal({type:"hangup"}); return; }
  await peer.setRemoteDescription(answer);
  for (const candidate of candidates) {
    if (!active()) return;
    await signal({type:"ice-candidate", candidate});
  }
}
