//! The pipelines being compared. Each renders `frames` frames of the same
//! scene at `fps` and writes an MP4.
//!
//! * `pipe`: today's path. Pack to yuv420p, copy into a ring of mappable
//!   buffers, map, memcpy into a frame pool, write to ffmpeg's stdin; ffmpeg
//!   uploads to the GPU again for h264_nvenc.
//! * `zero_copy`: pack to NV12 straight into buffers shared with CUDA, NVENC
//!   reads them in place; only the compressed bitstream reaches the CPU and
//!   goes to `ffmpeg -c copy`. `sessions` > 1 splits the timeline into that
//!   many chunks, each encoded by its own NVENC session and thread (the GPU
//!   has 2 NVENC engines), concatenated at the end.
//! * `render_only`: same rendering + NV12 pack, no encoding (ceiling).

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::Instant,
};

use anyhow::{Context, Result, anyhow, bail};

use crate::{
    ffmpeg::{Mux, RawPipe},
    gpu::{Gpu, Pack, Renderer},
    interop::{SharedBuffer, Timeline, TimelineHandle, Vk, cuda_context},
    nvenc::{self, Codec},
};

/// Frames in flight in the readback ring (as crates/render).
const READBACK_RING: usize = 6;
/// Shared NV12 buffers per NVENC session.
const NVENC_RING: usize = 4;

/// `ZC_DEPTH` overrides [`NVENC_DEPTH`] (experiments); the ring is depth + 1.
fn nvenc_depth() -> usize {
    std::env::var("ZC_DEPTH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(NVENC_DEPTH)
        .max(1)
}
/// Encodes queued in NVENC before the oldest bitstream is locked.
const NVENC_DEPTH: usize = 3;

pub fn frame_time(i: usize, fps: u32) -> f64 {
    10.0 + i as f64 / f64::from(fps)
}

/// Receives every packed frame (quality reference).
pub type FrameSink<'a> = dyn FnMut(&[u8]) -> Result<()> + 'a;

pub struct Timing {
    /// Until the encoder is ready (ffmpeg spawned / NVENC sessions open).
    pub setup_s: f64,
    pub total_s: f64,
}

/// Readback + raw pipe to ffmpeg. `sessions` > 1: the timeline is split in
/// that many chunks, each piped to its own ffmpeg (NVENC session), and the
/// parts are concatenated (`-c copy`) at the end, which is how the pipe path
/// can use both NVENC engines. `dump` (1 session only): also receive every
/// packed frame (reference for the quality comparison).
#[allow(clippy::too_many_arguments)]
pub fn pipe(
    gpu: &Gpu,
    r: &mut Renderer,
    codec: Codec,
    sessions: usize,
    frames: usize,
    fps: u32,
    out: &Path,
    mut dump: Option<&mut FrameSink<'_>>,
) -> Result<Timing> {
    let start = Instant::now();
    if dump.is_some() && sessions != 1 {
        bail!("frame dump needs a single session");
    }
    let (w, h) = (r.width, r.height);
    let bytes = Pack::I420.bytes(w, h);
    let packed = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("packed"),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let group = r.pack_group(&packed, Pack::I420)?;
    let ring: Vec<wgpu::Buffer> = (0..READBACK_RING)
        .map(|_| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
        .collect();
    type Pending = Option<(usize, Option<wgpu::SubmissionIndex>, Arc<AtomicU8>)>;
    let mut pending: Vec<Pending> = vec![None; READBACK_RING];
    let parts: Vec<PathBuf> = if sessions == 1 {
        vec![out.to_owned()]
    } else {
        (0..sessions)
            .map(|k| out.with_extension(format!("part{k}.mp4")))
            .collect()
    };
    let mut pipes = parts
        .iter()
        .map(|part| RawPipe::start(codec, w, h, fps, part))
        .collect::<Result<Vec<_>>>()?;
    let setup_s = start.elapsed().as_secs_f64();

    let mut drain =
        |slot: usize, pending: &mut Vec<Pending>, pipes: &mut Vec<RawPipe>| -> Result<()> {
            let Some((chunk, index, state)) = pending[slot].take() else {
                return Ok(());
            };
            while state.load(Ordering::Acquire) == 0 {
                gpu.device.poll(wgpu::PollType::Wait {
                    submission_index: index.clone(),
                    timeout: None,
                })?;
            }
            if state.load(Ordering::Acquire) != 1 {
                bail!("map failed");
            }
            {
                let view = ring[slot].get_mapped_range(..)?;
                if let Some(d) = dump.as_mut() {
                    d(&view)?;
                }
                pipes[chunk].write_frame(&view)?;
            }
            ring[slot].unmap();
            Ok(())
        };

    // Chunk frames interleaved so every ffmpeg is fed.
    let bounds: Vec<usize> = (0..=sessions).map(|k| k * frames / sessions).collect();
    let per_chunk = bounds.windows(2).map(|b| b[1] - b[0]).max().unwrap_or(0);
    let order = (0..per_chunk).flat_map(|step| {
        let bounds = &bounds;
        (0..sessions).filter_map(move |k| {
            (bounds[k] + step < bounds[k + 1]).then_some((k, bounds[k] + step))
        })
    });
    for (i, (chunk, frame)) in order.enumerate() {
        let slot = i % READBACK_RING;
        drain(slot, &mut pending, &mut pipes)?;
        let mut enc = r.encode(frame_time(frame, fps), Pack::I420, &group);
        enc.copy_buffer_to_buffer(&packed, 0, &ring[slot], 0, bytes);
        let index = gpu.queue.submit(Some(enc.finish()));
        let state = Arc::new(AtomicU8::new(0));
        let s = state.clone();
        ring[slot].map_async(wgpu::MapMode::Read, .., move |res| {
            s.store(if res.is_ok() { 1 } else { 2 }, Ordering::Release);
        });
        pending[slot] = Some((chunk, index, state));
        gpu.device.poll(wgpu::PollType::Poll)?;
    }
    for k in 0..READBACK_RING {
        drain((frames + k) % READBACK_RING, &mut pending, &mut pipes)?;
    }
    for p in pipes {
        p.finish()?;
    }
    if sessions > 1 {
        crate::ffmpeg::concat(&parts, out)?;
        for part in &parts {
            std::fs::remove_file(part)?;
        }
    }
    Ok(Timing {
        setup_s,
        total_s: start.elapsed().as_secs_f64(),
    })
}

/// NV12 row pitch for NVENC input buffers.
pub fn nv12_pitch(width: u32) -> u32 {
    width.next_multiple_of(256)
}

struct Job {
    frame: u64,
    slot: usize,
    value: u64,
}

/// Zero-copy: wgpu -> shared buffer -> CUDA pointer -> NVENC.
pub fn zero_copy(
    gpu: &Gpu,
    r: &mut Renderer,
    codec: Codec,
    sessions: usize,
    frames: usize,
    fps: u32,
    out: &Path,
) -> Result<Timing> {
    let start = Instant::now();
    let (w, h) = (r.width, r.height);
    let pitch = nv12_pitch(w);
    let pack = Pack::Nv12 { pitch };
    let vk = Vk::new(&gpu.device)?;
    let ctx = cuda_context(&vk)?;
    let timeline = Timeline::new(&vk)?;

    // Per session: shared buffers and their pack bind groups.
    let mut buffers: Vec<Vec<SharedBuffer>> = Vec::new();
    let mut groups: Vec<Vec<wgpu::BindGroup>> = Vec::new();
    for _ in 0..sessions {
        let mut b = Vec::new();
        let mut g = Vec::new();
        for _ in 0..nvenc_depth() + 1 {
            let shared = SharedBuffer::new(&gpu.device, &vk, &ctx, pack.bytes(w, h))?;
            g.push(r.pack_group(&shared.buffer, pack)?);
            b.push(shared);
        }
        buffers.push(b);
        groups.push(g);
    }

    // Chunk k covers frames [bounds[k], bounds[k + 1]).
    let bounds: Vec<usize> = (0..=sessions).map(|k| k * frames / sessions).collect();
    let mux = Arc::new(Mutex::new(Some(Mux::start(codec, fps, out)?)));

    let mut jobs: Vec<Option<Sender<Job>>> = Vec::new();
    // Free shared buffers of every session: (session, slot).
    let (free_tx, free) = channel::<(usize, usize)>();
    let mut ready: Vec<Receiver<Result<()>>> = Vec::new();
    let mut workers = Vec::new();
    for (k, session_buffers) in buffers.iter().enumerate() {
        let (job_tx, job_rx) = channel::<Job>();
        let free_tx = free_tx.clone();
        let (ready_tx, ready_rx) = channel::<Result<()>>();
        let dptrs: Vec<u64> = session_buffers.iter().map(|b| b.dptr).collect();
        let ctx = ctx.clone();
        let wait: TimelineHandle = timeline.handle();
        let mux = mux.clone();
        let settings = nvenc::Settings {
            codec,
            width: w,
            height: h,
            fps,
            pitch,
        };
        workers.push(thread::Builder::new().name(format!("nvenc-{k}")).spawn(
            move || -> Result<Vec<u8>> {
                encode_worker(
                    k, &ctx, &settings, &dptrs, &wait, job_rx, free_tx, ready_tx, &mux,
                )
            },
        )?);
        jobs.push(Some(job_tx));
        ready.push(ready_rx);
    }
    for r in &ready {
        r.recv().map_err(|_| anyhow!("NVENC worker died"))??;
    }
    let setup_s = start.elapsed().as_secs_f64();

    drop(free_tx);

    // Render the next frame of whichever session frees a buffer first, so a
    // busy NVENC session never stalls the others.
    let mut value = 0u64;
    let mut next: Vec<usize> = bounds[..sessions].to_vec();
    let mut dispatched = 0;
    let encode_only = std::env::var_os("ZC_STATIC").is_some();
    let render = (|| -> Result<()> {
        while dispatched < frames {
            let (k, slot) = free.recv().map_err(|_| anyhow!("NVENC workers stopped"))?;
            if next[k] >= bounds[k + 1] {
                continue;
            }
            let frame = next[k];
            next[k] += 1;
            // ZC_STATIC=1 (NVENC ceiling): only the first ring's worth of
            // frames is rendered, later frames re-encode those buffers.
            let job_value = if encode_only && frame - bounds[k] >= groups[k].len() {
                0
            } else {
                let enc = r.encode(frame_time(frame, fps), pack, &groups[k][slot]);
                value += 1;
                timeline.signal_on_next_submit(&gpu.queue, value)?;
                gpu.queue.submit(Some(enc.finish()));
                value
            };
            let tx = jobs[k].as_ref().expect("chunk not finished");
            tx.send(Job {
                frame: (frame - bounds[k]) as u64,
                slot,
                value: job_value,
            })
            .map_err(|_| anyhow!("NVENC worker {k} stopped"))?;
            if next[k] == bounds[k + 1] {
                // Chunk fully dispatched: let the worker drain.
                jobs[k] = None;
            }
            dispatched += 1;
        }
        Ok(())
    })();
    drop(jobs);
    let mut chunks = Vec::new();
    let mut first_err = render.err();
    for wkr in workers {
        match wkr.join().map_err(|_| anyhow!("NVENC worker panicked"))? {
            Ok(c) => chunks.push(c),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
    if let Some(e) = first_err {
        return Err(e);
    }
    let mut mux = mux.lock().unwrap().take().expect("mux");
    for c in &chunks[1..] {
        mux.write(c)?;
    }
    mux.finish()?;
    drop(groups);
    drop(buffers);
    drop(timeline);
    Ok(Timing {
        setup_s,
        total_s: start.elapsed().as_secs_f64(),
    })
}

#[allow(clippy::too_many_arguments)]
fn encode_worker(
    k: usize,
    ctx: &Arc<cudarc::driver::CudaContext>,
    settings: &nvenc::Settings,
    dptrs: &[u64],
    wait: &TimelineHandle,
    jobs: Receiver<Job>,
    free: Sender<(usize, usize)>,
    ready: Sender<Result<()>>,
    mux: &Mutex<Option<Mux>>,
) -> Result<Vec<u8>> {
    let depth = nvenc_depth();
    let setup = (|| -> Result<nvenc::Encoder> {
        let mut e = nvenc::Encoder::new(ctx, settings, depth)?;
        for &d in dptrs {
            e.register(d)?;
        }
        Ok(e)
    })();
    let mut enc = match setup {
        Ok(e) => {
            let _ = ready.send(Ok(()));
            e
        }
        Err(e) => {
            let _ = ready.send(Err(anyhow!("{e:#}")));
            return Err(e);
        }
    };
    for slot in 0..dptrs.len() {
        let _ = free.send((k, slot));
    }
    // Session 0 streams into the muxer; later chunks are appended at the end.
    let mut chunk = Vec::new();
    let mut sink = |data: &[u8]| -> Result<()> {
        if k == 0 {
            mux.lock()
                .unwrap()
                .as_mut()
                .context("muxer closed")?
                .write(data)
        } else {
            chunk.extend_from_slice(data);
            Ok(())
        }
    };
    let mut inflight = std::collections::VecDeque::new();
    let mut next_bitstream = 0;
    // ZC_TRACE=1: where the worker's time goes.
    let trace = std::env::var_os("ZC_TRACE").is_some();
    let (mut t_job, mut t_wait, mut t_collect, mut t_submit) = (0.0, 0.0, 0.0, 0.0);
    let mut clock = Instant::now();
    let mut lap = |acc: &mut f64| {
        let now = Instant::now();
        *acc += (now - clock).as_secs_f64();
        clock = now;
    };

    for job in jobs {
        lap(&mut t_job);
        // Collect the oldest first: NVENC works while the GPU finishes this
        // job's frame, so the fence wait below is usually already over.
        if inflight.len() == depth {
            let (bs, mapped, slot) = inflight.pop_front().expect("full");
            enc.collect(bs, mapped, &mut sink)?;
            let _ = free.send((k, slot));
        }
        lap(&mut t_collect);
        wait.wait(job.value)?;
        lap(&mut t_wait);
        let mapped = enc.submit(job.slot, next_bitstream, job.frame)?;
        inflight.push_back((next_bitstream, mapped, job.slot));
        next_bitstream = (next_bitstream + 1) % depth;
        lap(&mut t_submit);
    }
    if trace {
        eprintln!(
            "nvenc-{k}: waiting for jobs {t_job:.3} s, render fence {t_wait:.3} s, lock bitstream {t_collect:.3} s, encode call {t_submit:.3} s"
        );
    }
    while let Some((bs, mapped, slot)) = inflight.pop_front() {
        enc.collect(bs, mapped, &mut sink)?;
        let _ = free.send((k, slot));
    }
    enc.finish()?;
    drop(enc);
    Ok(chunk)
}

/// Render + NV12 pack only, waiting for the GPU at the end: the ceiling.
pub fn render_only(gpu: &Gpu, r: &mut Renderer, frames: usize, fps: u32) -> Result<Timing> {
    let start = Instant::now();
    let pack = Pack::Nv12 {
        pitch: nv12_pitch(r.width),
    };
    let targets: Vec<wgpu::Buffer> = (0..NVENC_RING)
        .map(|_| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("nv12"),
                size: pack.bytes(r.width, r.height),
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        })
        .collect();
    let groups = targets
        .iter()
        .map(|t| r.pack_group(t, pack))
        .collect::<Result<Vec<_>>>()?;
    let setup_s = start.elapsed().as_secs_f64();
    let mut queued = std::collections::VecDeque::new();
    for i in 0..frames {
        let enc = r.encode(frame_time(i, fps), pack, &groups[i % NVENC_RING]);
        queued.push_back(gpu.queue.submit(Some(enc.finish())));
        // Back-pressure like the encoders: at most a ring of frames queued.
        if queued.len() > NVENC_RING {
            let submission_index = queued.pop_front().flatten();
            gpu.device.poll(wgpu::PollType::Wait {
                submission_index,
                timeout: None,
            })?;
        }
    }
    gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
    Ok(Timing {
        setup_s,
        total_s: start.elapsed().as_secs_f64(),
    })
}
