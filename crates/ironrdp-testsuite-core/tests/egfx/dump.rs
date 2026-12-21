//! The `IRONRDP_EGFX_DUMP` screen dump must exist only in builds that opt in.
//!
//! Why this test exists: the decoded screen can contain credentials, and a
//! library must not write it to a path taken from the process environment. The
//! dump is therefore compiled in only with the non-default `debug-dump` feature
//! of `ironrdp-egfx` (forwarded here as `egfx-debug-dump`).
//!
//! Setting an environment variable in this process would need `unsafe`, so each
//! test re-runs this test binary as a child process with the variable set and
//! checks the files the child leaves behind. The child, `child_decode_progressive_frame`,
//! is `#[ignore]` so it only runs when a parent selects it, and it asserts that
//! a frame really reached the handler, so a "no file" result cannot come from a
//! frame that was never decoded.

use core::sync::atomic::{AtomicUsize, Ordering};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ironrdp_core::encode_vec;
use ironrdp_dvc::DvcProcessor as _;
use ironrdp_egfx::client::{BitmapUpdate, GraphicsPipelineClient, GraphicsPipelineHandler, Surface};
use ironrdp_egfx::pdu::{
    CapabilitiesConfirmPdu, CapabilitiesV8Flags, CapabilitySet, Codec2Type, CreateSurfacePdu, GfxPdu, PixelFormat,
    WireToSurface2Pdu,
};
use ironrdp_graphics::zgfx::wrap_uncompressed;
use ironrdp_pdu::codecs::rfx::RfxRectangle;
use ironrdp_pdu::codecs::rfx::progressive::{
    ComponentCodecQuant, FLAG_DWT_REDUCE_EXTRAPOLATE, ProgressiveBlock, ProgressiveContextPdu,
    ProgressiveFrameBeginPdu, ProgressiveFrameEndPdu, ProgressiveRegion, ProgressiveSyncPdu, ProgressiveTile,
    TileSimple, encode_progressive_stream,
};

const DUMP_ENV: &str = "IRONRDP_EGFX_DUMP";
const CHILD_TEST: &str = "egfx::dump::child_decode_progressive_frame";
const SURFACE_ID: u16 = 1;

struct CountingHandler {
    bitmaps: Arc<AtomicUsize>,
}

impl GraphicsPipelineHandler for CountingHandler {
    fn on_capabilities_confirmed(&mut self, _caps: &CapabilitySet) {}
    fn on_reset_graphics(&mut self, _width: u32, _height: u32) {}
    fn on_surface_created(&mut self, _surface: &Surface) {}
    fn on_surface_deleted(&mut self, _surface_id: u16) {}
    fn on_surface_mapped(&mut self, _surface_id: u16, _x: u32, _y: u32) {}
    fn on_bitmap_updated(&mut self, _update: BitmapUpdate) {
        self.bitmaps.fetch_add(1, Ordering::SeqCst);
    }
    fn on_frame_complete(&mut self, _frame_id: u32) {}
    fn on_close(&mut self) {}
    fn on_unhandled_pdu(&mut self, _pdu: &GfxPdu) {}
}

fn encode_for_process(pdu: &GfxPdu) -> Vec<u8> {
    let raw = encode_vec(pdu).expect("encode GfxPdu");
    wrap_uncompressed(&raw)
}

/// One 64x64 TILE_SIMPLE progressive frame: SYNC, CONTEXT, FRAME_BEGIN, REGION, FRAME_END.
fn progressive_frame() -> Vec<u8> {
    let quant = ComponentCodecQuant::LOSSLESS;
    let region = ProgressiveRegion {
        tile_size: 0x40,
        rects: vec![RfxRectangle {
            x: 0,
            y: 0,
            width: 64,
            height: 64,
        }],
        quant_vals: vec![quant],
        quant_prog_vals: vec![],
        flags: FLAG_DWT_REDUCE_EXTRAPOLATE,
        tiles: vec![ProgressiveTile::Simple(TileSimple {
            quant_idx_y: 0,
            quant_idx_cb: 0,
            quant_idx_cr: 0,
            x_idx: 0,
            y_idx: 0,
            flags: 0,
            y_data: &[0x00],
            cb_data: &[0x00],
            cr_data: &[0x00],
            tail_data: &[],
        })],
    };
    encode_progressive_stream(&[
        ProgressiveBlock::Sync(ProgressiveSyncPdu),
        ProgressiveBlock::Context(ProgressiveContextPdu {
            context_id: 0,
            tile_size: 0x0040,
            flags: FLAG_DWT_REDUCE_EXTRAPOLATE,
        }),
        ProgressiveBlock::FrameBegin(ProgressiveFrameBeginPdu {
            frame_index: 0,
            region_count: 1,
        }),
        ProgressiveBlock::Region(region),
        ProgressiveBlock::FrameEnd(ProgressiveFrameEndPdu),
    ])
    .expect("encode progressive stream")
}

/// Child mode: feed one progressive frame through a client. The parent sets the
/// environment variable; this test never touches it.
#[test]
#[ignore = "child process of the dump tests; run only when selected by name"]
fn child_decode_progressive_frame() {
    let bitmaps = Arc::new(AtomicUsize::new(0));
    let mut client = GraphicsPipelineClient::new(
        Box::new(CountingHandler {
            bitmaps: Arc::clone(&bitmaps),
        }),
        None,
    );

    let confirm = GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(CapabilitySet::V8 {
        flags: CapabilitiesV8Flags::empty(),
    }));
    client.process(0, &encode_for_process(&confirm)).expect("confirm");

    let create = GfxPdu::CreateSurface(CreateSurfacePdu {
        surface_id: SURFACE_ID,
        width: 64,
        height: 64,
        pixel_format: PixelFormat::XRgb,
    });
    client.process(0, &encode_for_process(&create)).expect("create surface");

    let frame = GfxPdu::WireToSurface2(WireToSurface2Pdu {
        surface_id: SURFACE_ID,
        codec_id: Codec2Type::RemoteFxProgressive,
        codec_context_id: 0,
        pixel_format: PixelFormat::XRgb,
        bitmap_data: progressive_frame(),
    });
    client
        .process(0, &encode_for_process(&frame))
        .expect("progressive frame");

    assert_eq!(
        bitmaps.load(Ordering::SeqCst),
        1,
        "the progressive frame must reach the handler, otherwise the dump tests prove nothing"
    );
}

/// Run the child with `IRONRDP_EGFX_DUMP` pointing at `dump_path`.
fn run_child_with_dump_env(dump_path: &Path) {
    let exe = std::env::current_exe().expect("current test exe");
    let output = Command::new(exe)
        .args(["--ignored", "--exact", CHILD_TEST, "--test-threads=1"])
        .env(DUMP_ENV, dump_path)
        .output()
        .expect("spawn child test process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "child must run and pass (status {:?})\nstdout:\n{stdout}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

/// An exclusively created, empty directory that is removed on drop, even when
/// the test panics.
///
/// `create_dir` (not `create_dir_all`) fails if the name already exists, so
/// this test never reuses or deletes a directory it did not create. The probe
/// file proves the directory is writable: the dump code ignores write errors, so
/// without the probe an unwritable directory would make the "no file" test pass
/// even with the gate removed.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ironrdp-egfx-dump-{}-{nanos}-{name}", std::process::id()));
        std::fs::create_dir(&dir).expect("create a fresh scratch dir (must not already exist)");
        let scratch = Self(dir);

        let probe = scratch.0.join("probe");
        std::fs::write(&probe, b"writable").expect("scratch dir must be writable");
        assert_eq!(std::fs::read(&probe).expect("read probe back"), b"writable");
        std::fs::remove_file(&probe).expect("remove probe");

        scratch
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[cfg(not(feature = "egfx-debug-dump"))]
fn env_var_writes_no_file_without_debug_dump_feature() {
    let dir = ScratchDir::new("off");
    let dump = dir.path().join("screen.rgba");

    run_child_with_dump_env(&dump);

    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .expect("read scratch dir")
        .map(|e| e.expect("dir entry").path())
        .collect();
    assert!(
        leftovers.is_empty(),
        "IRONRDP_EGFX_DUMP must be ignored without the debug-dump feature, found {leftovers:?}"
    );
}

/// Positive control: with the feature on, the same child run does write the dump,
/// so the negative test above can fail if the gate is removed.
#[test]
#[cfg(feature = "egfx-debug-dump")]
fn env_var_writes_screen_with_debug_dump_feature() {
    let dir = ScratchDir::new("on");
    let dump = dir.path().join("screen.rgba");

    run_child_with_dump_env(&dump);

    let written = std::fs::read(&dump);
    let dims = std::fs::read_to_string(dir.path().join("screen.dims"));
    assert_eq!(written.expect("dump file written").len(), 64 * 64 * 4);
    assert_eq!(dims.expect("dims sidecar written"), "64x64");
}
