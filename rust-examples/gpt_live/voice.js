const button = document.getElementById("toggle");
const status = document.getElementById("status");
const transcript = document.getElementById("conversation");
const duplex = document.body.hasAttribute("data-duplex");
let current;

function hangUp(call, message) {
  if (call !== current) return;
  current = undefined;
  document.getElementById("transport").disabled = false;
  call.closePeer?.();
  if (call.socket) call.socket.close();
  call.stream?.getTracks().forEach(track => track.stop());
  call.capture?.disconnect();
  if (call.context) call.context.close().catch(() => {});
  button.textContent = "Start conversation";
  status.textContent = message;
}

function play(call, data) {
  const pcm = new DataView(data);
  if (!pcm.byteLength || pcm.byteLength % 2) return;
  const context = call.context;
  // Duplex can stream several seconds ahead. Trim excess silence only,
  // preserving speech even when the microphone picks up another speaker.
  call.playAt = Math.max(context.currentTime, call.playAt);
  if (duplex && call.playAt - context.currentTime >= 0.25) {
    let quiet = true;
    for (let i = 0; i < pcm.byteLength; i += 2) {
      if (Math.abs(pcm.getInt16(i, true)) > 16) { quiet = false; break; }
    }
    if (quiet) return;
  }
  const buffer = context.createBuffer(1, pcm.byteLength / 2, 24000);
  const output = buffer.getChannelData(0);
  for (let i = 0; i < output.length; i++) output[i] = pcm.getInt16(i * 2, true) / 32768;
  const source = context.createBufferSource();
  source.buffer = buffer;
  source.connect(context.destination);
  source.start(call.playAt);
  call.playAt += buffer.duration;
  source.onended = () => call.playing.delete(source);
  call.playing.add(source);
}

const notices = new Map([
  ["session_started", call => {
    call.ready = true;
    status.textContent = "Listening";
  }],
  ["session_ended", call => hangUp(call, call.ready ? "Call ended" : "Could not start the call. Check the server output and model access.")],
  ["clear_audio", call => {
    for (const source of call.playing) source.stop();
    call.playing.clear();
    call.playAt = 0;
  }],
  ["speaking", (call, event) => {
    if (!duplex) call.speakers.clear();
    if (event.speaking) call.speakers.add(event.who);
    else call.speakers.delete(event.who);
    if (call.speakers.size > 1) status.textContent = "Both speaking";
    else if (call.speakers.has("user")) status.textContent = "You are speaking";
    else status.textContent = call.speakers.size ? "Assistant is speaking" : "Listening";
  }],
  ["transcription", (_, event) => {
    if (!event.is_final || !event.text?.trim()) return;
    const line = document.createElement("p");
    const speaker = document.createElement("strong");
    speaker.textContent = event.role === "user" ? "You" : "Assistant";
    line.append(speaker, document.createTextNode(event.text));
    transcript.append(line);
  }],
]);

async function start(call) {
  if (!navigator.mediaDevices?.getUserMedia) throw new Error("Microphone access requires localhost or HTTPS.");
  if (document.getElementById("transport").value === "WebRTC") {
    return startWebRtc(call, event => {
      if (call === current) notices.get(event.type)?.(call, event);
    }, message => hangUp(call, message), () => call === current);
  }
  call.context = new AudioContext();
  await call.context.resume();
  if (call !== current) return;
  const stream = await navigator.mediaDevices.getUserMedia({audio: {channelCount: 1, echoCancellation: true}});
  if (call !== current) { stream.getTracks().forEach(track => track.stop()); return; }
  call.stream = stream;
  await call.context.audioWorklet.addModule("/capture.js");
  if (call !== current) return;
  const capture = new AudioWorkletNode(call.context, "roomkit-capture", {numberOfOutputs: 0});
  call.capture = capture;
  call.context.createMediaStreamSource(stream).connect(capture);
  const url = new URL("/ws", location.href);
  url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
  const socket = new WebSocket(url);
  call.socket = socket;
  socket.binaryType = "arraybuffer";
  status.textContent = "Connecting…";
  socket.onmessage = ({data}) => {
    if (call !== current) return;
    if (typeof data === "string") {
      const event = JSON.parse(data);
      notices.get(event.type)?.(call, event);
    } else play(call, data);
  };
  socket.onclose = () => hangUp(call, call.ready ? "Disconnected" : "Could not start the call. Check the server output and model access.");
  capture.port.onmessage = ({data}) => {
    if (call.ready && socket.readyState === WebSocket.OPEN && socket.bufferedAmount < 65536) socket.send(data);
  };
}

button.onclick = () => {
  if (current) { hangUp(current, "Call ended"); return; }
  const call = {ready: false, playAt: 0, playing: new Set(), speakers: new Set()};
  current = call;
  document.getElementById("transport").disabled = true;
  transcript.replaceChildren();
  button.textContent = "Hang up";
  status.textContent = "Waiting for microphone…";
  start(call).catch(error => hangUp(call, error.message));
};
window.addEventListener("pagehide", () => { if (current) hangUp(current, "Call ended"); });
