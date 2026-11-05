#![allow(clippy::print_stdout)]

use core::num::ParseIntError;
use core::str::FromStr;
use core::time::Duration;
use std::path::PathBuf;

use anyhow::Context as _;
use clap::Parser;
use clap::clap_derive::ValueEnum;
use ironrdp::connector::{self, Credentials};
use ironrdp::pdu::gcc::MultiTransportFlags;
use ironrdp::pdu::rdp::capability_sets::{MajorPlatformType, client_codecs_capabilities};
use ironrdp::pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_mstsgu::GwConnectTarget;
use std::io::IsTerminal as _;
use tap::prelude::*;
use url::Url;

const DEFAULT_WIDTH: u16 = 1920;
const DEFAULT_HEIGHT: u16 = 1080;

fn resolve_desktop_size(
    width: Option<u16>,
    height: Option<u16>,
    property_width: Option<i64>,
    property_height: Option<i64>,
) -> anyhow::Result<connector::DesktopSize> {
    match (width, height) {
        (Some(width), Some(height)) => {
            return Ok(connector::DesktopSize { width, height });
        }
        (Some(_), None) | (None, Some(_)) => {
            anyhow::bail!("desktop width and height must be provided together");
        }
        (None, None) => {}
    }

    match (property_width, property_height) {
        (Some(width), Some(height)) => Ok(connector::DesktopSize {
            width: u16::try_from(width).context("desktop width from .rdp file")?,
            height: u16::try_from(height).context("desktop height from .rdp file")?,
        }),
        (Some(_), None) | (None, Some(_)) => {
            anyhow::bail!("desktop width and height from .rdp file must both be present");
        }
        (None, None) => Ok(connector::DesktopSize {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
        }),
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub log_file: Option<String>,
    pub gw: Option<GwConnectTarget>,
    pub destination: Destination,
    pub connector: connector::Config,
    pub clipboard_type: ClipboardType,
    pub rdcleanpath: Option<RDCleanPathConfig>,

    /// DVC channel <-> named pipe proxy configuration.
    ///
    /// Each configured proxy enables IronRDP to connect to DVC channel and create a named pipe
    /// server, which will be used for proxying DVC messages to/from user-defined DVC logic
    /// implemented as named pipe clients (either in the same process or in a different process).
    pub dvc_pipe_proxies: Vec<DvcProxyInfo>,

    /// Paths to DVC client plugin DLLs to load (Windows only).
    ///
    /// Each DLL is loaded via `LoadLibraryW` and its `VirtualChannelGetInstance` export is called
    /// to obtain DVC plugin COM objects. Example: `C:\Windows\System32\webauthn.dll`.
    #[cfg(windows)]
    pub dvc_plugins: Vec<PathBuf>,

    /// Register the EGFX graphics pipeline DVC channel and log received PDUs.
    ///
    /// When enabled, the client advertises AVC420 capability and logs every GFX PDU
    /// received from the server. This is useful for observing whether the server switches
    /// from bitmap updates to EGFX traffic. Requires the `egfx` feature flag.
    pub egfx: bool,

    /// Enable RDP auto-reconnect: capture the server auto-reconnect cookie and,
    /// on an unexpected drop, attempt a bounded reconnect carrying the derived
    /// client cookie ([MS-RDPBCGR] 2.2.4). Off by default.
    pub auto_reconnect: bool,

    /// Opt in to AVC444/AVC444v2 dual-stream H.264 (4:4:4) EGFX decode.
    ///
    /// When enabled (and `egfx` + `openh264` are available), the client advertises
    /// V10.7 so the server may select AVC444, and reconstructs YUV 4:4:4 from the
    /// luma + chroma-auxiliary sub-streams. Default is off: the client advertises
    /// AVC420 (V8.1) only, so a server never selects AVC444 and the AVC420 render
    /// path is untouched. Experimental and not validated end-to-end.
    pub avc444: bool,

    /// Interval of input inactivity after which a fake mouse-move event is injected
    /// to prevent the remote session from locking (`--prevent-session-lock`, minutes).
    ///
    /// `None` (the default) never injects synthetic input, so an idle session locks
    /// per the server's own policy.
    pub fake_events_interval: Option<Duration>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum ClipboardType {
    Default,
    Stub,
    #[cfg(windows)]
    Windows,
    None,
}

fn compression_type_from_level(level: u32) -> anyhow::Result<ironrdp::pdu::rdp::client_info::CompressionType> {
    use ironrdp::pdu::rdp::client_info::CompressionType;

    match level {
        0 => Ok(CompressionType::K8),
        1 => Ok(CompressionType::K64),
        2 => Ok(CompressionType::Rdp6),
        3 => Ok(CompressionType::Rdp61),
        _ => anyhow::bail!("Invalid compression level. Valid values are 0, 1, 2, 3."),
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
enum MultitransportMode {
    Off,
    Reliable,
    PreferReliable,
    Lossy,
    PreferLossy,
}

fn multitransport_flags_from_mode(mode: MultitransportMode) -> Option<MultiTransportFlags> {
    use MultitransportMode as Mode;

    match mode {
        Mode::Off => None,
        Mode::Reliable => Some(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR),
        Mode::PreferReliable => Some(
            MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR
                | MultiTransportFlags::TRANSPORT_TYPE_UDP_PREFERRED
                | MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP,
        ),
        Mode::Lossy => Some(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECL),
        Mode::PreferLossy => Some(
            MultiTransportFlags::TRANSPORT_TYPE_UDP_FECL
                | MultiTransportFlags::TRANSPORT_TYPE_UDP_PREFERRED
                | MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP,
        ),
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
enum KeyboardType {
    IbmPcXt,
    OlivettiIco,
    IbmPcAt,
    IbmEnhanced,
    Nokia1050,
    Nokia9140,
    Japanese,
}

impl KeyboardType {
    fn parse(keyboard_type: KeyboardType) -> ironrdp::pdu::gcc::KeyboardType {
        match keyboard_type {
            KeyboardType::IbmEnhanced => ironrdp::pdu::gcc::KeyboardType::IbmEnhanced,
            KeyboardType::IbmPcAt => ironrdp::pdu::gcc::KeyboardType::IbmPcAt,
            KeyboardType::IbmPcXt => ironrdp::pdu::gcc::KeyboardType::IbmPcXt,
            KeyboardType::OlivettiIco => ironrdp::pdu::gcc::KeyboardType::OlivettiIco,
            KeyboardType::Nokia1050 => ironrdp::pdu::gcc::KeyboardType::Nokia1050,
            KeyboardType::Nokia9140 => ironrdp::pdu::gcc::KeyboardType::Nokia9140,
            KeyboardType::Japanese => ironrdp::pdu::gcc::KeyboardType::Japanese,
        }
    }
}

fn parse_hex(input: &str) -> Result<u32, ParseIntError> {
    if input.starts_with("0x") {
        u32::from_str_radix(input.get(2..).unwrap_or(""), 16)
    } else {
        input.parse::<u32>()
    }
}

/// Returns the active keyboard layout code for the current thread.
///
/// On Windows, this reads the low 16 bits of the thread keyboard layout handle
/// (`HKL`) returned by `GetKeyboardLayout(0)`, which is the language identifier
/// that RDP uses as the keyboard layout code.  On all other platforms, returns
/// `0` so the server falls back to its own default active input locale.
fn detect_keyboard_layout() -> u32 {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
        // SAFETY: `GetKeyboardLayout(0)` queries the keyboard layout of the calling
        // thread. It has no preconditions and always returns a valid `HKL` handle
        // (a null handle simply means "no layout", which the mask below reduces to 0).
        let hkl = unsafe { GetKeyboardLayout(0) };
        // The low 16 bits of the pointer-sized `HKL` are the language identifier that
        // RDP uses as the keyboard layout code. Read the pointer's address without a
        // lossy `as` cast, mask to 16 bits (so the value always fits in `u32`), then
        // convert infallibly.
        u32::try_from(hkl.0.addr() & 0xFFFF).unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    name: String,
    port: u16,
}

impl Destination {
    pub fn new(addr: impl Into<String>) -> anyhow::Result<Self> {
        const RDP_DEFAULT_PORT: u16 = 3389;

        let addr = addr.into();

        if let Some(addr_split) = addr.rsplit_once(':') {
            if let Ok(sock_addr) = addr.parse::<core::net::SocketAddr>() {
                Ok(Self {
                    name: sock_addr.ip().to_string(),
                    port: sock_addr.port(),
                })
            } else if addr.parse::<core::net::Ipv6Addr>().is_ok() {
                Ok(Self {
                    name: addr,
                    port: RDP_DEFAULT_PORT,
                })
            } else {
                Ok(Self {
                    name: addr_split.0.to_owned(),
                    port: addr_split.1.parse().context("invalid port")?,
                })
            }
        } else {
            Ok(Self {
                name: addr,
                port: RDP_DEFAULT_PORT,
            })
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl FromStr for Destination {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl From<Destination> for connector::ServerName {
    fn from(value: Destination) -> Self {
        Self::new(value.name)
    }
}

impl From<&Destination> for connector::ServerName {
    fn from(value: &Destination) -> Self {
        Self::new(&value.name)
    }
}

#[derive(Clone, Debug)]
pub struct RDCleanPathConfig {
    pub url: Url,
    pub auth_token: String,
}

#[derive(Clone, Debug)]
pub struct DvcProxyInfo {
    pub channel_name: String,
    pub pipe_name: String,
}

impl FromStr for DvcProxyInfo {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split('=');
        let channel_name = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing DVC channel name"))?
            .to_owned();
        let pipe_name = parts
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing DVC proxy pipe name"))?
            .to_owned();

        Ok(Self {
            channel_name,
            pipe_name,
        })
    }
}

/// Devolutions IronRDP client
#[derive(Parser, Debug)]
#[clap(author = "Devolutions", about = "Devolutions-IronRDP client")]
#[clap(version = crate::version::VERSION, long_about = None)]
struct Args {
    /// A file with IronRDP client logs
    #[clap(short, long, value_parser)]
    log_file: Option<String>,

    #[clap(long, value_parser)]
    gw_endpoint: Option<String>,
    #[clap(long, value_parser)]
    gw_user: Option<String>,
    #[clap(long, value_parser)]
    gw_pass: Option<String>,

    /// An address on which the client will connect.
    destination: Option<Destination>,

    /// Path to a .rdp file to read the configuration from.
    #[clap(long)]
    rdp_file: Option<PathBuf>,

    /// A target RDP server user name
    #[clap(short, long)]
    username: Option<String>,

    /// An optional target RDP server domain name
    #[clap(short, long)]
    domain: Option<String>,

    /// A target RDP server user password
    #[clap(short, long)]
    password: Option<String>,

    /// Read the target RDP server password from standard input
    ///
    /// Intended for unattended callers that can provide a private pipe. The input is bounded
    /// and is never written to logs or the process command line.
    #[clap(long, conflicts_with = "password")]
    password_stdin: bool,

    /// Proxy URL to connect to for the RDCleanPath
    #[clap(long, requires("rdcleanpath_token"))]
    rdcleanpath_url: Option<Url>,

    /// Authentication token to insert in the RDCleanPath packet
    #[clap(long, requires("rdcleanpath_url"))]
    rdcleanpath_token: Option<String>,

    /// The keyboard type
    #[clap(long, value_enum, default_value_t = KeyboardType::IbmEnhanced)]
    keyboard_type: KeyboardType,

    /// The keyboard subtype (an original equipment manufacturer-dependent value)
    #[clap(long, default_value_t = 0)]
    keyboard_subtype: u32,

    /// The number of function keys on the keyboard
    #[clap(long, default_value_t = 12)]
    keyboard_functional_keys_count: u32,

    /// The input method editor (IME) file name associated with the active input locale
    #[clap(long, default_value_t = String::from(""))]
    ime_file_name: String,

    /// Contains a value that uniquely identifies the client
    #[clap(long, default_value_t = String::from(""))]
    dig_product_id: String,

    /// Enable thin client
    #[clap(long)]
    thin_client: bool,

    /// Enable small cache
    #[clap(long)]
    small_cache: bool,

    /// Set required color depth. Currently only 32 and 16 bit color depths are supported
    #[clap(long)]
    color_depth: Option<u32>,

    /// Initial desktop width to request from the server.
    #[clap(long, requires("height"))]
    width: Option<u16>,

    /// Initial desktop height to request from the server.
    #[clap(long, requires("width"))]
    height: Option<u16>,

    /// Desired desktop width for the RDP session.
    ///
    /// Populates the same `desktopwidth` property an `.rdp` file would, so it only takes
    /// effect when `--width`/`--height` are not given.
    #[clap(long, requires("desktop_height"), value_parser = clap::value_parser!(u16).range(1..=8192))]
    desktop_width: Option<u16>,

    /// Desired desktop height for the RDP session.
    ///
    /// Populates the same `desktopheight` property an `.rdp` file would, so it only takes
    /// effect when `--width`/`--height` are not given.
    #[clap(long, requires("desktop_width"), value_parser = clap::value_parser!(u16).range(1..=8192))]
    desktop_height: Option<u16>,

    /// Scaling factor for desktop applications, as a percentage (100 to 500).
    #[clap(long, value_parser = clap::value_parser!(u32).range(100..=500))]
    scale_desktop: Option<u32>,

    /// Prevents session locking by injecting fake mouse movement events when the connection
    /// is idle (interval in minutes).
    #[clap(long)]
    prevent_session_lock: Option<u32>,

    /// Ignore mouse pointer messages sent by the server. Increases performance when enabled, as the
    /// client could skip costly software rendering of the pointer with alpha blending
    #[clap(long)]
    no_server_pointer: bool,

    /// Enabled capability versions. Each bit represents enabling a capability version
    /// starting from V8 to V10_7
    #[clap(long, value_parser = parse_hex, default_value_t = 0)]
    capabilities: u32,

    /// Automatically logon to the server by passing the INFO_AUTOLOGON flag
    ///
    /// This flag is ignored if CredSSP authentication is used.
    /// You can use `--no-credssp` to ensure it’s not.
    #[clap(long)]
    autologon: bool,

    /// Disable TLS + Graphical login (legacy authentication method)
    ///
    /// Disabling this in order to enforce usage of CredSSP (NLA) is recommended.
    #[clap(long)]
    no_tls: bool,

    /// Disable TLS + Network Level Authentication (NLA) using CredSSP
    ///
    /// NLA is used to authenticates RDP clients and servers before sending credentials over the network.
    /// It’s not recommended to disable this.
    #[clap(long, alias = "no-nla")]
    no_credssp: bool,

    /// The clipboard type
    #[clap(long, value_enum, default_value_t = ClipboardType::Default)]
    clipboard_type: ClipboardType,

    /// The bitmap codecs to use (remotefx:on, ...)
    #[clap(long, num_args = 1.., value_delimiter = ',')]
    codecs: Vec<String>,

    /// Enable bulk compression support (default: true).
    ///
    /// When enabled, the client advertises support for bulk compression and the
    /// server may send compressed PDUs. Use `--compression-enabled=false` to
    /// disable.
    #[clap(long, default_value_t = true, action = clap::ArgAction::Set)]
    compression_enabled: bool,

    /// Bulk compression level to negotiate with the server.
    ///
    /// Valid values:
    ///   0 — MPPC with 8 KB history (RDP 4.0)
    ///   1 — MPPC with 64 KB history (RDP 5.0)
    ///   2 — NCRUSH (RDP 6.0)
    ///   3 — XCRUSH (RDP 6.1)
    #[clap(long, value_parser = clap::value_parser!(u32).range(0..=3), default_value_t = 3)]
    compression_level: u32,

    /// Advertise RDP multitransport capability.
    ///
    /// This is currently experimental on the Windows-native client. When the
    /// server requests a UDP sideband, IronRDP still replies with a standards-
    /// compliant abort response until the native UDP transport path is implemented.
    #[clap(long, value_enum, default_value_t = MultitransportMode::Off)]
    multitransport: MultitransportMode,

    /// Add DVC channel named pipe proxy
    ///
    /// The format is `<name>=<pipe>`, e.g., `ChannelName=PipeName` where `ChannelName` is the name of the channel,
    /// and `PipeName` is the name of the named pipe to connect to (without OS-specific prefix).
    /// `<pipe>` will automatically be prefixed with `\\.\pipe\` on Windows.
    #[clap(long)]
    dvc_proxy: Vec<DvcProxyInfo>,
    /// Load a DVC client plugin DLL (Windows only).
    ///
    /// Path to a DVC plugin DLL that exports VirtualChannelGetInstance.
    /// Example: C:\Windows\System32\webauthn.dll
    #[cfg(windows)]
    #[clap(long)]
    dvc_plugin: Vec<PathBuf>,

    /// Enable experimental EGFX graphics pipeline (logs GFX PDUs, does not decode H.264)
    ///
    /// Registers the RDPEGFX DVC channel and advertises AVC420 capability so the server
    /// may switch from bitmap updates to EGFX traffic. Requires the `egfx` feature.
    #[clap(long, default_value_t = false)]
    egfx: bool,

    /// Opt in to experimental AVC444/AVC444v2 dual-stream H.264 (4:4:4) EGFX decode.
    ///
    /// Advertises EGFX V10.7 so the server may select AVC444 and reconstructs YUV
    /// 4:4:4 from the luma + chroma sub-streams. Requires `--egfx` and the
    /// `openh264` feature. Off by default (AVC420-only advertisement) so the
    /// working AVC420 render path is never affected; not validated end-to-end.
    #[clap(long, default_value_t = false)]
    avc444: bool,

    /// Advertise connect-time network auto-detection (RNS_UD_CS_SUPPORT_NET_CHAR_AUTODETECT)
    /// and answer the server's RTT/bandwidth measurement requests.
    ///
    /// FreeRDP-based servers (e.g. gnome-remote-desktop) gate audio-output redirection on
    /// this flag. Opt-in because it changes the connect-time handshake; the connector
    /// consumes and answers the server's Auto-Detect Request sequence so Licensing stays
    /// in sync.
    #[clap(long, default_value_t = false)]
    network_autodetect: bool,

    /// Enable RDP auto-reconnect ([MS-RDPBCGR] 2.2.4).
    ///
    /// When set, the client captures the server-issued auto-reconnect cookie
    /// (Save Session Info PDU) and, on an unexpected connection drop, attempts a
    /// bounded reconnect that sends the derived client auto-reconnect cookie so
    /// the server re-attaches the existing session instead of starting a new one.
    ///
    /// Opt-in: with the flag off (default) the connect path and drop behaviour
    /// are byte-for-byte unchanged.
    #[clap(long, default_value_t = false)]
    auto_reconnect: bool,

    /// Keyboard layout code sent to the server (e.g., 0x00000409 for US English).
    ///
    /// When omitted, the layout is auto-detected from the active input locale on Windows.
    /// On other platforms, 0 is used so the server falls back to its own default layout.
    /// Common codes: 0x00000409 (en-US), 0x00000809 (en-GB), 0x0000040C (fr-FR),
    /// 0x00000407 (de-DE), 0x00000411 (ja-JP), 0x00000412 (ko-KR).
    #[clap(long, value_parser = parse_hex)]
    keyboard_layout: Option<u32>,
}

impl Config {
    pub fn parse_args() -> anyhow::Result<Self> {
        use ironrdp_cfg::PropertySetExt as _;

        let args = Args::parse();

        let mut properties = ironrdp_propertyset::PropertySet::new();

        if let Some(rdp_file) = args.rdp_file {
            let input =
                std::fs::read_to_string(&rdp_file).with_context(|| format!("failed to read {}", rdp_file.display()))?;

            if let Err(errors) = ironrdp_rdpfile::load(&mut properties, &input) {
                for e in errors {
                    #[expect(clippy::print_stderr)]
                    {
                        eprintln!("Error when reading {}: {e}", rdp_file.display())
                    }
                }
            }
        }

        let mut gw = args.gw_endpoint.map(|gw_addr| GwConnectTarget {
            gw_endpoint: gw_addr,
            gw_user: String::new(),
            gw_pass: String::new(),
            server: String::new(), // TODO: non-standard port? also dont use here?
        });

        if let Some(ref mut gw) = gw {
            gw.gw_user = if let Some(gw_user) = args.gw_user {
                gw_user
            } else {
                inquire::Text::new("Gateway username:")
                    .prompt()
                    .context("Username prompt")?
            };

            gw.gw_pass = if let Some(gw_pass) = args.gw_pass {
                gw_pass
            } else {
                inquire::Password::new("Gateway password:")
                    .without_confirmation()
                    .prompt()
                    .context("Password prompt")?
            };
        };

        let active_manager = crate::profile::ProfileManager::load();
        let active_prof = active_manager.active_profile();

        let destination = if let Some(destination) = args.destination {
            destination
        } else if let Some(destination) = properties.full_address() {
            if let Some(port) = properties.server_port() {
                format!("{destination}:{port}").parse()
            } else {
                destination.parse()
            }
            .context("invalid destination")?
        } else if std::io::stdin().is_terminal() {
            inquire::Text::new("Server address:")
                .prompt()
                .context("Address prompt")?
                .pipe(Destination::new)?
        } else {
            Destination::new(format!("{}:{}", active_prof.host, active_prof.port))?
        };

        if let Some(ref mut gw) = gw {
            gw.server = destination.name.clone(); // TODO
        }

        let username = if let Some(username) = args.username {
            username
        } else if let Some(username) = properties.username() {
            username.to_owned()
        } else if std::io::stdin().is_terminal() {
            inquire::Text::new("Username:").prompt().context("Username prompt")?
        } else if !active_prof.username.is_empty() {
            active_prof.username.clone()
        } else {
            "user".to_string()
        };

        let password = if let Some(password) = args.password {
            password
        } else if args.password_stdin {
            read_password_from(std::io::stdin().lock()).context("read password from standard input")?
        } else if let Some(password) = properties.clear_text_password() {
            password.to_owned()
        } else if std::io::stdin().is_terminal() {
            inquire::Password::new("Password:")
                .without_confirmation()
                .prompt()
                .context("Password prompt")?
        } else if !active_prof.pass_token.is_empty() {
            active_prof.pass_token.clone()
        } else {
            "pass".to_string()
        };

        let codecs: Vec<_> = args.codecs.iter().map(|s| s.as_str()).collect();
        let codecs = match client_codecs_capabilities(&codecs) {
            Ok(codecs) => codecs,
            Err(help) => {
                print!("{help}");
                std::process::exit(0);
            }
        };
        let mut bitmap = connector::BitmapConfig {
            color_depth: 32,
            lossy_compression: true,
            codecs,
        };

        if let Some(color_depth) = args.color_depth {
            if color_depth != 16 && color_depth != 32 {
                anyhow::bail!("Invalid color depth. Only 16 and 32 bit color depths are supported.");
            }
            bitmap.color_depth = color_depth;
        };

        let clipboard_type = if args.clipboard_type == ClipboardType::Default {
            #[cfg(windows)]
            {
                ClipboardType::Windows
            }
            #[cfg(not(windows))]
            {
                ClipboardType::None
            }
        } else {
            args.clipboard_type
        };

        let compression_type = if args.compression_enabled {
            Some(compression_type_from_level(args.compression_level)?)
        } else {
            None
        };

        // `--desktop-width`/`--desktop-height` seed the same properties an `.rdp` file would,
        // so they fall in behind `--width`/`--height` in `resolve_desktop_size` below.
        if let Some(width) = args.desktop_width {
            properties.insert("desktopwidth", i64::from(width));
        }
        if let Some(height) = args.desktop_height {
            properties.insert("desktopheight", i64::from(height));
        }

        let desktop_size = resolve_desktop_size(
            args.width,
            args.height,
            properties.desktop_width(),
            properties.desktop_height(),
        )?;

        // Make a duration from the cmdline argument (minutes).
        let fake_events_interval = args
            .prevent_session_lock
            .map(|v| Duration::from_secs(u64::from(v) * 60));

        let keyboard_layout = match args.keyboard_layout {
            Some(layout) => layout,
            None => {
                let detected = detect_keyboard_layout();
                if detected != 0 {
                    tracing::debug!(
                        keyboard_layout = format_args!("0x{detected:08X}"),
                        "Auto-detected keyboard layout"
                    );
                }
                detected
            }
        };

        // Only enable EGFX when it is both requested (`--egfx`) and compiled in.
        // Advertising Graphics Pipeline support without the `egfx` feature is a
        // footgun: the server (e.g. gnome-remote-desktop 46) then opens the
        // `Microsoft::Windows::RDS::Graphics` DVC, but the client has no listener
        // registered for it and answers the Create Request with NO_LISTENER
        // (0xC0000001). GRD's handover instance treats that as fatal and tears the
        // session down (surfacing as ERRINFO_BAD_CAPABILITIES), so a build without
        // the feature would dead-end the handover instead of falling back to the
        // classic bitmap path.
        let egfx_enabled = {
            #[cfg(feature = "egfx")]
            {
                args.egfx
            }
            #[cfg(not(feature = "egfx"))]
            {
                if args.egfx {
                    tracing::warn!(
                        "--egfx was requested but this binary was built without the `egfx` \
                         feature; ignoring it and not advertising Graphics Pipeline support. \
                         Rebuild with `--features openh264` (or `egfx`) to enable EGFX."
                    );
                }
                false
            }
        };

        let connector = connector::Config {
            credentials: Credentials::UsernamePassword { username, password },
            domain: args.domain,
            enable_tls: !args.no_tls,
            enable_credssp: !args.no_credssp,
            keyboard_type: KeyboardType::parse(args.keyboard_type),
            keyboard_subtype: args.keyboard_subtype,
            keyboard_layout,
            keyboard_functional_keys_count: args.keyboard_functional_keys_count,
            ime_file_name: args.ime_file_name,
            dig_product_id: args.dig_product_id,
            desktop_size,
            desktop_scale_factor: args.scale_desktop.unwrap_or(0), // Default to 0 per FreeRDP
            bitmap: Some(bitmap),
            // Advertise Graphics Pipeline support when EGFX is requested, so EGFX-only
            // servers (e.g. gnome-remote-desktop 46+) accept the connection.
            enable_graphics_pipeline: egfx_enabled,
            network_autodetect: args.network_autodetect,
            client_build: semver::Version::parse(crate::version::VERSION)
                .map_or(0, |v| v.major * 100 + v.minor * 10 + v.patch)
                .pipe(u32::try_from)
                .context("build version")?,
            client_name: whoami::hostname().unwrap_or_else(|_| "ironrdp".to_owned()),
            // NOTE: hardcode this value like in freerdp
            // https://github.com/FreeRDP/FreeRDP/blob/4e24b966c86fdf494a782f0dfcfc43a057a2ea60/libfreerdp/core/settings.c#LL49C34-L49C70
            client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(),
            platform: match whoami::platform() {
                whoami::Platform::Windows => MajorPlatformType::WINDOWS,
                whoami::Platform::Linux => MajorPlatformType::UNIX,
                whoami::Platform::Mac => MajorPlatformType::MACINTOSH,
                whoami::Platform::Ios => MajorPlatformType::IOS,
                whoami::Platform::Android => MajorPlatformType::ANDROID,
                _ => MajorPlatformType::UNSPECIFIED,
            },
            hardware_id: None,
            license_cache: None,
            // Set per reconnect attempt by the auto-reconnect path; None keeps
            // the initial connect byte-identical.
            reconnect_cookie: None,
            enable_server_pointer: !args.no_server_pointer,
            autologon: args.autologon,
            enable_audio_playback: true,
            request_data: None,
            pointer_software_rendering: false,
            multitransport_flags: multitransport_flags_from_mode(args.multitransport),
            compression_type,
            performance_flags: PerformanceFlags::default(),
            timezone_info: TimezoneInfo::default(),
            alternate_shell: String::new(),
            work_dir: String::new(),
        };

        let rdcleanpath = args
            .rdcleanpath_url
            .zip(args.rdcleanpath_token)
            .map(|(url, auth_token)| RDCleanPathConfig { url, auth_token });

        Ok(Self {
            log_file: args.log_file,
            gw,
            destination,
            connector,
            clipboard_type,
            rdcleanpath,
            dvc_pipe_proxies: args.dvc_proxy,
            #[cfg(windows)]
            dvc_plugins: args.dvc_plugin,
            egfx: egfx_enabled,
            auto_reconnect: args.auto_reconnect,
            avc444: args.avc444,
            fake_events_interval,
        })
    }
}

fn read_password_from(reader: impl std::io::Read) -> anyhow::Result<String> {
    use std::io::Read as _;

    const MAX_PASSWORD_BYTES: usize = 16 * 1024;

    let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(128));
    let input_limit = u64::try_from(MAX_PASSWORD_BYTES + 1).context("password input limit")?;
    reader
        .take(input_limit)
        .read_to_end(&mut bytes)
        .context("read password input")?;

    if MAX_PASSWORD_BYTES < bytes.len() {
        anyhow::bail!("password input exceeds {MAX_PASSWORD_BYTES} bytes");
    }

    while matches!(bytes.last(), Some(b'\r' | b'\n')) {
        bytes.pop();
    }

    if bytes.is_empty() {
        anyhow::bail!("password input is empty");
    }

    let password = core::str::from_utf8(&bytes).context("password input is not valid UTF-8")?;
    Ok(password.to_owned())
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;
    use ironrdp::pdu::gcc::MultiTransportFlags;

    use super::{Args, MultitransportMode, multitransport_flags_from_mode, read_password_from, resolve_desktop_size};

    #[test]
    fn password_stdin_conflicts_with_password_argument() {
        let error = Args::try_parse_from([
            "ironrdp-client",
            "server.example",
            "--password",
            "not-a-real-secret",
            "--password-stdin",
        ])
        .expect_err("password sources must be mutually exclusive");

        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn reads_bounded_password_from_standard_input() {
        let password = read_password_from(std::io::Cursor::new(b"not-a-real-secret\r\n"))
            .expect("valid password input should be accepted");

        assert_eq!(password, "not-a-real-secret");
    }

    #[test]
    fn rejects_empty_password_from_standard_input() {
        let error =
            read_password_from(std::io::Cursor::new(b"\r\n")).expect_err("empty password input must be rejected");

        assert!(error.to_string().contains("password input is empty"));
    }

    #[test]
    fn rejects_oversized_password_from_standard_input() {
        let input = vec![b'x'; 16 * 1024 + 1];
        let error =
            read_password_from(std::io::Cursor::new(input)).expect_err("oversized password input must be rejected");

        assert!(error.to_string().contains("password input exceeds"));
    }

    #[test]
    fn rejects_non_utf8_password_from_standard_input() {
        let error =
            read_password_from(std::io::Cursor::new([0xff])).expect_err("non-UTF-8 password input must be rejected");

        assert!(error.to_string().contains("not valid UTF-8"));
    }

    #[test]
    fn resolve_desktop_size_prefers_cli_values() {
        let size = resolve_desktop_size(Some(1600), Some(900), Some(1280), Some(720)).expect("desktop size");

        assert_eq!(size.width, 1600);
        assert_eq!(size.height, 900);
    }

    #[test]
    fn resolve_desktop_size_uses_rdp_file_values() {
        let size = resolve_desktop_size(None, None, Some(1366), Some(768)).expect("desktop size");

        assert_eq!(size.width, 1366);
        assert_eq!(size.height, 768);
    }

    #[test]
    fn resolve_desktop_size_rejects_partial_values() {
        let error = resolve_desktop_size(Some(1280), None, None, None).expect_err("partial cli size must fail");
        assert!(
            error
                .to_string()
                .contains("desktop width and height must be provided together")
        );
    }

    #[test]
    fn multitransport_mode_off_disables_capability() {
        assert_eq!(multitransport_flags_from_mode(MultitransportMode::Off), None);
    }

    #[test]
    fn multitransport_mode_prefer_reliable_sets_expected_flags() {
        let flags = multitransport_flags_from_mode(MultitransportMode::PreferReliable).expect("flags should be set");

        assert!(flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR));
        assert!(flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_PREFERRED));
        assert!(flags.contains(MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP));
        assert!(!flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECL));
    }

    #[test]
    fn multitransport_mode_lossy_sets_only_lossy_flag() {
        let flags = multitransport_flags_from_mode(MultitransportMode::Lossy).expect("flags should be set");

        assert!(flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECL));
        assert!(!flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR));
        assert!(!flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_PREFERRED));
        assert!(!flags.contains(MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP));
    }

    #[test]
    fn multitransport_mode_prefer_lossy_sets_expected_flags() {
        let flags = multitransport_flags_from_mode(MultitransportMode::PreferLossy).expect("flags should be set");

        assert!(flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECL));
        assert!(flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_PREFERRED));
        assert!(flags.contains(MultiTransportFlags::SOFT_SYNC_TCP_TO_UDP));
        assert!(!flags.contains(MultiTransportFlags::TRANSPORT_TYPE_UDP_FECR));
    }

    #[test]
    fn cli_parser_accepts_multitransport_mode() {
        let args = Args::try_parse_from(["ironrdp-client", "server.example", "--multitransport", "prefer-lossy"])
            .expect("multitransport CLI parse");

        assert_eq!(args.multitransport, MultitransportMode::PreferLossy);
    }

    #[test]
    fn cli_parser_accepts_desktop_width_and_height() {
        let args = Args::try_parse_from([
            "ironrdp-client",
            "server.example",
            "--desktop-width",
            "1600",
            "--desktop-height",
            "900",
        ])
        .expect("desktop-width/height CLI parse");

        assert_eq!(args.desktop_width, Some(1600));
        assert_eq!(args.desktop_height, Some(900));
    }

    #[test]
    fn cli_parser_rejects_lone_desktop_width() {
        let error = Args::try_parse_from(["ironrdp-client", "server.example", "--desktop-width", "1600"])
            .expect_err("desktop-width without desktop-height must fail");

        assert_eq!(error.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn cli_parser_accepts_scale_desktop() {
        let args = Args::try_parse_from(["ironrdp-client", "server.example", "--scale-desktop", "150"])
            .expect("scale-desktop CLI parse");

        assert_eq!(args.scale_desktop, Some(150));
    }

    #[test]
    fn cli_parser_rejects_out_of_range_scale_desktop() {
        let error = Args::try_parse_from(["ironrdp-client", "server.example", "--scale-desktop", "50"])
            .expect_err("scale-desktop below 100 must fail");

        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    }

    #[test]
    fn cli_parser_accepts_prevent_session_lock() {
        let args = Args::try_parse_from(["ironrdp-client", "server.example", "--prevent-session-lock", "5"])
            .expect("prevent-session-lock CLI parse");

        assert_eq!(args.prevent_session_lock, Some(5));
    }
}
