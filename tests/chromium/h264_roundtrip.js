async function verifyH264(mp4Url) {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 64;
  const ctx = canvas.getContext("2d");
  const video = document.createElement("video");
  video.muted = true;
  video.src = mp4Url;
  const ended = new Promise((resolve, reject) => {
    video.onended = resolve;
    video.onerror = () => reject(new Error("H.264 MP4 playback failed: " + video.error.message));
  });
  await Promise.all([ended, video.play()]);
  ctx.drawImage(video, 0, 0);
  const [red, green, blue] = ctx.getImageData(32, 32, 1, 1).data;
  const playedRed = video.currentTime > 0 && red > 200 && green < 50 && blue < 50;
  if (!playedRed) throw new Error("Incorrect H.264 MP4 playback pixels");

  ctx.fillStyle = "red";
  ctx.fillRect(0, 0, 64, 64);

  const chunks = [];
  let decodedRed = false;
  let codecError;
  const error = e => { codecError = e; };
  const encoder = new VideoEncoder({
    output(chunk, metadata) { chunks.push({ chunk, config: metadata.decoderConfig }); },
    error,
  });
  const decoder = new VideoDecoder({
    output(frame) {
      ctx.clearRect(0, 0, 64, 64);
      ctx.drawImage(frame, 0, 0);
      frame.close();
      const [r, g, b] = ctx.getImageData(32, 32, 1, 1).data;
      decodedRed = r > 200 && g < 50 && b < 50;
    },
    error,
  });
  const codec = "avc1.42001e";
  try {
    encoder.configure({ codec, width: 64, height: 64, bitrate: 200000,
      framerate: 30, hardwareAcceleration: "prefer-software", avc: { format: "avc" } });
    const frame = new VideoFrame(canvas, { timestamp: 0 });
    try {
      encoder.encode(frame, { keyFrame: true });
    } finally {
      frame.close();
    }
    await encoder.flush();
    if (chunks.length !== 1 || !chunks[0].chunk.byteLength) throw new Error("Missing H.264 frame");
    const { chunk, config } = chunks[0];
    decoder.configure(config);
    decoder.decode(chunk);
    await decoder.flush();
    if (!decodedRed) throw new Error("Decoded H.264 frame has incorrect pixels");
    return { codec, playedRed, encodedBytes: chunk.byteLength, decodedRed };
  } catch (failure) {
    throw codecError || failure;
  } finally {
    if (encoder.state !== "closed") encoder.close();
    if (decoder.state !== "closed") decoder.close();
  }
}
