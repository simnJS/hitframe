//! Thin NVENC session over the raw nvEncodeAPI (12.1 headers, driver 595
//! accepts them): CUDA device, NV12 CUDA device pointers as input, settings
//! mirroring what `crates/encode` asks ffmpeg's h264_nvenc / hevc_nvenc for
//! (`-preset p2 -rc vbr -cq 23 -b:v 0 -maxrate …`, ffmpeg's defaults for the
//! rest: tune hq, profile main, GOP 250, no B-frames, BT.709 limited VUI).

use std::{
    ffi::{CStr, c_void},
    ptr,
    sync::Arc,
};

use anyhow::{Result, anyhow, bail};
use cudarc::driver::CudaContext;
use nvidia_video_codec_sdk::{
    ENCODE_API,
    sys::nvEncodeAPI::{
        GUID, NV_ENC_BUFFER_FORMAT, NV_ENC_BUFFER_USAGE, NV_ENC_CAPS, NV_ENC_CAPS_PARAM,
        NV_ENC_CAPS_PARAM_VER, NV_ENC_CODEC_H264_GUID, NV_ENC_CODEC_HEVC_GUID, NV_ENC_CONFIG,
        NV_ENC_CONFIG_VER, NV_ENC_CREATE_BITSTREAM_BUFFER, NV_ENC_CREATE_BITSTREAM_BUFFER_VER,
        NV_ENC_DEVICE_TYPE, NV_ENC_H264_PROFILE_MAIN_GUID, NV_ENC_HEVC_PROFILE_MAIN_GUID,
        NV_ENC_INITIALIZE_PARAMS, NV_ENC_INITIALIZE_PARAMS_VER, NV_ENC_INPUT_RESOURCE_TYPE,
        NV_ENC_LOCK_BITSTREAM, NV_ENC_LOCK_BITSTREAM_VER, NV_ENC_MAP_INPUT_RESOURCE,
        NV_ENC_MAP_INPUT_RESOURCE_VER, NV_ENC_MULTI_PASS, NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS,
        NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER, NV_ENC_PARAMS_RC_MODE, NV_ENC_PIC_FLAGS,
        NV_ENC_PIC_PARAMS, NV_ENC_PIC_PARAMS_VER, NV_ENC_PIC_STRUCT, NV_ENC_PRESET_CONFIG,
        NV_ENC_PRESET_CONFIG_VER, NV_ENC_PRESET_P2_GUID, NV_ENC_REGISTER_RESOURCE,
        NV_ENC_REGISTER_RESOURCE_VER, NV_ENC_TUNING_INFO, NV_ENC_VUI_COLOR_PRIMARIES,
        NV_ENC_VUI_MATRIX_COEFFS, NV_ENC_VUI_TRANSFER_CHARACTERISTIC, NV_ENC_VUI_VIDEO_FORMAT,
        NVENCAPI_VERSION, NVENCSTATUS,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
}

impl Codec {
    pub fn ffmpeg_demuxer(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
        }
    }
    pub fn ffmpeg_encoder(self) -> &'static str {
        match self {
            Codec::H264 => "h264_nvenc",
            Codec::Hevc => "hevc_nvenc",
        }
    }
}

/// `crates/encode`'s NVENC VBR ceiling for Quality::Standard.
pub fn maxrate_kbps(width: u32, height: u32, fps: u32) -> u32 {
    let pixels = f64::from(width) * f64::from(height);
    let scale = pixels / (1920.0 * 1080.0) * (f64::from(fps) / 60.0).sqrt();
    (20_000.0 * scale).max(500.0) as u32
}

pub struct Settings {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// NV12 row pitch of the input buffers, bytes.
    pub pitch: u32,
}

pub struct Encoder {
    enc: *mut c_void,
    codec_guid: GUID,
    width: u32,
    height: u32,
    pitch: u32,
    bitstreams: Vec<*mut c_void>,
    registered: Vec<*mut c_void>,
    _ctx: Arc<CudaContext>,
}

fn check(status: NVENCSTATUS, what: &str, enc: *mut c_void) -> Result<()> {
    if status == NVENCSTATUS::NV_ENC_SUCCESS {
        return Ok(());
    }
    let detail = if enc.is_null() {
        String::new()
    } else {
        let s = unsafe { (ENCODE_API.get_last_error_string)(enc) };
        if s.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
        }
    };
    Err(anyhow!("{what}: {status:?} {detail}"))
}

impl Encoder {
    /// Open and initialise a session on `ctx`, with `bitstreams` output buffers.
    pub fn new(ctx: &Arc<CudaContext>, s: &Settings, bitstreams: usize) -> Result<Encoder> {
        ctx.bind_to_thread()?;
        let mut enc = ptr::null_mut();
        let mut open = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
            version: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
            deviceType: NV_ENC_DEVICE_TYPE::NV_ENC_DEVICE_TYPE_CUDA,
            device: ctx.cu_ctx().cast(),
            apiVersion: NVENCAPI_VERSION,
            ..Default::default()
        };
        let status = unsafe { (ENCODE_API.open_encode_session_ex)(&mut open, &mut enc) };
        if status != NVENCSTATUS::NV_ENC_SUCCESS {
            if !enc.is_null() {
                unsafe { (ENCODE_API.destroy_encoder)(enc) };
            }
            bail!("nvEncOpenEncodeSessionEx: {status:?}");
        }
        let (codec_guid, profile_guid): (GUID, GUID) = match s.codec {
            Codec::H264 => (NV_ENC_CODEC_H264_GUID, NV_ENC_H264_PROFILE_MAIN_GUID),
            Codec::Hevc => (NV_ENC_CODEC_HEVC_GUID, NV_ENC_HEVC_PROFILE_MAIN_GUID),
        };
        let mut this = Encoder {
            enc,
            codec_guid,
            width: s.width,
            height: s.height,
            pitch: s.pitch,
            bitstreams: Vec::new(),
            registered: Vec::new(),
            _ctx: ctx.clone(),
        };

        let tuning = NV_ENC_TUNING_INFO::NV_ENC_TUNING_INFO_HIGH_QUALITY;
        let mut preset = NV_ENC_PRESET_CONFIG {
            version: NV_ENC_PRESET_CONFIG_VER,
            presetCfg: NV_ENC_CONFIG {
                version: NV_ENC_CONFIG_VER,
                ..Default::default()
            },
            ..Default::default()
        };
        check(
            unsafe {
                (ENCODE_API.get_encode_preset_config_ex)(
                    enc,
                    codec_guid,
                    NV_ENC_PRESET_P2_GUID,
                    tuning,
                    &mut preset,
                )
            },
            "nvEncGetEncodePresetConfigEx",
            enc,
        )?;
        let mut cfg = preset.presetCfg;
        cfg.version = NV_ENC_CONFIG_VER;
        cfg.profileGUID = profile_guid;
        cfg.gopLength = 250;
        cfg.frameIntervalP = 1;
        let rc = &mut cfg.rcParams;
        rc.rateControlMode = NV_ENC_PARAMS_RC_MODE::NV_ENC_PARAMS_RC_VBR;
        rc.averageBitRate = 0;
        rc.maxBitRate = maxrate_kbps(s.width, s.height, s.fps) * 1000;
        rc.targetQuality = 23;
        rc.targetQualityLSB = 0;
        rc.multiPass = NV_ENC_MULTI_PASS::NV_ENC_MULTI_PASS_DISABLED;
        macro_rules! vui {
            ($v:expr) => {{
                let v = $v;
                v.videoSignalTypePresentFlag = 1;
                v.videoFormat = NV_ENC_VUI_VIDEO_FORMAT::NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
                v.videoFullRangeFlag = 0;
                v.colourDescriptionPresentFlag = 1;
                v.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES::NV_ENC_VUI_COLOR_PRIMARIES_BT709;
                v.transferCharacteristics =
                    NV_ENC_VUI_TRANSFER_CHARACTERISTIC::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
                v.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS::NV_ENC_VUI_MATRIX_COEFFS_BT709;
            }};
        }
        unsafe {
            match s.codec {
                Codec::H264 => {
                    let h = &mut cfg.encodeCodecConfig.h264Config;
                    h.idrPeriod = 250;
                    h.set_repeatSPSPPS(1);
                    h.sliceMode = 3;
                    h.sliceModeData = 1;
                    vui!(&mut h.h264VUIParameters);
                }
                Codec::Hevc => {
                    let h = &mut cfg.encodeCodecConfig.hevcConfig;
                    h.idrPeriod = 250;
                    h.set_repeatSPSPPS(1);
                    h.sliceMode = 3;
                    h.sliceModeData = 1;
                    vui!(&mut h.hevcVUIParameters);
                }
            }
        }
        let mut init = NV_ENC_INITIALIZE_PARAMS {
            version: NV_ENC_INITIALIZE_PARAMS_VER,
            encodeGUID: codec_guid,
            presetGUID: NV_ENC_PRESET_P2_GUID,
            encodeWidth: s.width,
            encodeHeight: s.height,
            darWidth: s.width,
            darHeight: s.height,
            frameRateNum: s.fps,
            frameRateDen: 1,
            enablePTD: 1,
            encodeConfig: &mut cfg,
            maxEncodeWidth: s.width,
            maxEncodeHeight: s.height,
            tuningInfo: tuning,
            ..Default::default()
        };
        check(
            unsafe { (ENCODE_API.initialize_encoder)(enc, &mut init) },
            "nvEncInitializeEncoder",
            enc,
        )?;

        for _ in 0..bitstreams {
            let mut b = NV_ENC_CREATE_BITSTREAM_BUFFER {
                version: NV_ENC_CREATE_BITSTREAM_BUFFER_VER,
                ..Default::default()
            };
            check(
                unsafe { (ENCODE_API.create_bitstream_buffer)(enc, &mut b) },
                "nvEncCreateBitstreamBuffer",
                enc,
            )?;
            this.bitstreams.push(b.bitstreamBuffer);
        }
        Ok(this)
    }

    /// NVENC engines on this GPU (`NV_ENC_CAPS_NUM_ENCODER_ENGINES`): how
    /// many sessions run in parallel.
    pub fn engines(&self) -> Result<i32> {
        let mut caps = NV_ENC_CAPS_PARAM {
            version: NV_ENC_CAPS_PARAM_VER,
            capsToQuery: NV_ENC_CAPS::NV_ENC_CAPS_NUM_ENCODER_ENGINES,
            ..Default::default()
        };
        let mut value = 0;
        check(
            unsafe {
                (ENCODE_API.get_encode_caps)(self.enc, self.codec_guid, &mut caps, &mut value)
            },
            "nvEncGetEncodeCaps",
            self.enc,
        )?;
        Ok(value)
    }

    /// Register an NV12 CUDA device pointer; returns its input index.
    pub fn register(&mut self, dptr: u64) -> Result<usize> {
        let mut r = NV_ENC_REGISTER_RESOURCE {
            version: NV_ENC_REGISTER_RESOURCE_VER,
            resourceType: NV_ENC_INPUT_RESOURCE_TYPE::NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR,
            width: self.width,
            height: self.height,
            pitch: self.pitch,
            resourceToRegister: dptr as *mut c_void,
            bufferFormat: NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_NV12,
            bufferUsage: NV_ENC_BUFFER_USAGE::NV_ENC_INPUT_IMAGE,
            ..Default::default()
        };
        check(
            unsafe { (ENCODE_API.register_resource)(self.enc, &mut r) },
            "nvEncRegisterResource",
            self.enc,
        )?;
        self.registered.push(r.registeredResource);
        Ok(self.registered.len() - 1)
    }

    /// Queue the encode of input `input` into bitstream buffer `bitstream`.
    /// Returns the mapped input, to unmap once the bitstream is locked.
    pub fn submit(&mut self, input: usize, bitstream: usize, frame: u64) -> Result<Mapped> {
        let mut map = NV_ENC_MAP_INPUT_RESOURCE {
            version: NV_ENC_MAP_INPUT_RESOURCE_VER,
            registeredResource: self.registered[input],
            ..Default::default()
        };
        check(
            unsafe { (ENCODE_API.map_input_resource)(self.enc, &mut map) },
            "nvEncMapInputResource",
            self.enc,
        )?;
        let mut pic = NV_ENC_PIC_PARAMS {
            version: NV_ENC_PIC_PARAMS_VER,
            inputWidth: self.width,
            inputHeight: self.height,
            inputPitch: self.pitch,
            inputBuffer: map.mappedResource,
            outputBitstream: self.bitstreams[bitstream],
            bufferFmt: map.mappedBufferFmt,
            pictureStruct: NV_ENC_PIC_STRUCT::NV_ENC_PIC_STRUCT_FRAME,
            inputTimeStamp: frame,
            frameIdx: frame as u32,
            ..Default::default()
        };
        let status = unsafe { (ENCODE_API.encode_picture)(self.enc, &mut pic) };
        // No B-frames: every picture produces output, NEED_MORE_INPUT is unexpected.
        check(status, "nvEncEncodePicture", self.enc)?;
        Ok(Mapped(map.mappedResource))
    }

    /// Wait for `bitstream`, hand its bytes to `out`, release it and `mapped`.
    pub fn collect(
        &mut self,
        bitstream: usize,
        mapped: Mapped,
        out: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut lock = NV_ENC_LOCK_BITSTREAM {
            version: NV_ENC_LOCK_BITSTREAM_VER,
            outputBitstream: self.bitstreams[bitstream],
            ..Default::default()
        };
        check(
            unsafe { (ENCODE_API.lock_bitstream)(self.enc, &mut lock) },
            "nvEncLockBitstream",
            self.enc,
        )?;
        let data = unsafe {
            std::slice::from_raw_parts(
                lock.bitstreamBufferPtr as *const u8,
                lock.bitstreamSizeInBytes as usize,
            )
        };
        let result = out(data);
        check(
            unsafe { (ENCODE_API.unlock_bitstream)(self.enc, self.bitstreams[bitstream]) },
            "nvEncUnlockBitstream",
            self.enc,
        )?;
        check(
            unsafe { (ENCODE_API.unmap_input_resource)(self.enc, mapped.0) },
            "nvEncUnmapInputResource",
            self.enc,
        )?;
        result
    }

    /// Signal end of stream (flushes; no output expected without B-frames).
    pub fn finish(&mut self) -> Result<()> {
        let mut pic = NV_ENC_PIC_PARAMS {
            version: NV_ENC_PIC_PARAMS_VER,
            encodePicFlags: NV_ENC_PIC_FLAGS::NV_ENC_PIC_FLAG_EOS as u32,
            ..Default::default()
        };
        check(
            unsafe { (ENCODE_API.encode_picture)(self.enc, &mut pic) },
            "nvEncEncodePicture(EOS)",
            self.enc,
        )
    }
}

pub struct Mapped(*mut c_void);

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            for r in self.registered.drain(..) {
                (ENCODE_API.unregister_resource)(self.enc, r);
            }
            for b in self.bitstreams.drain(..) {
                (ENCODE_API.destroy_bitstream_buffer)(self.enc, b);
            }
            (ENCODE_API.destroy_encoder)(self.enc);
        }
    }
}
