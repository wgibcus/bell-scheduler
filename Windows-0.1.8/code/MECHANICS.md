# Windows port

The selected log and transferred Rust source contain no executable addresses. The addresses below belong to the earlier Linux analysis supplied with the project. The Windows port uses those rules with these changes and implementation details.

* A missing schedule starts paused (Desk::new), as requested by the transfer notes. Saved schedules retain their state.
* Desk::ui requests capture on frame 120. The background loop in service::run polls every 50 ms and starts at boot when enabled (service.ps1 automatic startup, scm.rs entry). Library::for_schedule stores uploads in %ProgramData%/Bell Scheduler/Music and %ProgramData%/Bell Scheduler/Bells. The service-confirm dialog in console.rs draws the browser URL QR at 196 points.
* PowerGuard::update requests continuous system availability (0x80000001) while scheduling. This prevents idle sleep, but Windows can still shut down.
* Microphone input is mono at 16000 Hz (microphone::RATE). Phone prompts use 8000 Hz (Config::clip). Local playback and packet mirroring use 44100 Hz stereo (audio::Remote).
* The transferred LibriVox speaker IDs use Piper with the original model configuration. Kokoro and Melo use Sherpa ONNX.

## Historical Linux analysis supplied in the transfer

# Bell Scheduler mechanics

The supplied Linux package contains Rust source. I compiled a separate Linux x86-64 analysis executable from that source using the locally available eframe revision. The scheduler, date and calendar, audio, and storage modules were kept unchanged. The desktop copy adapts the window callback, style setup, accessibility role, and screenshot callback to that eframe revision.

Addresses below are relative to the analysis ELF, SHA-256 `d65f07aa87ed1e9ce7fc51935c566ce573cdcdd8d54a3daba6ffe2c80dc5ea34`. Add `0x100000` for the addresses shown by the local Ghidra loader. They identify the analysis executable from this build. Source names identify the corresponding original functions.

Ghidra decompiled the selected desktop functions in an address-directed pass after the whole-program tool call timed out. A second ELF, built around the same unchanged scheduler modules, was used to read the scheduling predicates independently. The desktop string search (evidence `ev_5f140abf91f3a18545381cffe947a2db647fa6cb92d5e275668069cdecf12b12`) traced Short Day to the schedule panel, the manual ring button to the sidebar, and the schedule filename and version marker to the storage and format functions.

| Rule | Value | Analysis ELF function and original source |
| --- | --- | --- |
| Window width | 1120 points | function 0x7a3560 (src/main.rs main) |
| Window height | 756 points | function 0x7a3560 (src/main.rs main) |
| Minimum window width | 850 points | function 0x7a3560 (src/main.rs main) |
| Minimum window height | 660 points | function 0x7a3560 (src/main.rs main) |
| Sidebar width | 274 points | function 0x7a7b50 (src/main.rs Desk::dashboard) |
| Screenshot frame | 120 frames | function 0x7a7c80 (src/main.rs Desk::update) |
| Poll interval | 50 ms | function 0x7a7c80 (src/main.rs Desk::update) |
| Initial schedule active | Yes | function 0x7a5770 (src/main.rs Desk::new) |
| Default new bell time | 09:00 | functions 0x7a4ff0 and 0x7b60a0 (Editor::new and its default-time closure) |
| Default repeat mask | 31 | functions 0x7a4ff0 and 0x7b60a0 (Editor::new and its default-time closure) |
| Bell name limit | 80 characters | function 0x7a64f0 (src/main.rs Desk::dialogs) |
| Clock format | 24-hour local time | function 0x7a9ac0 and 0x7a9780 (src/schedule.rs local_clock and parse_time) |
| Short day bit | 7 | function 0x7a8eb0 (src/schedule.rs Clock::scheduled_day) |
| Short day expiration | Manual override applies only to the current local date and expires at midnight. | functions 0x7a8eb0 and 0x7a7c80 (Clock::scheduled_day and desktop update) |
| Ring rule | Match current minute, enabled bell and current day. Evaluate each local minute once per date, even while paused. | function 0x7a9180 (src/schedule.rs Ringer::due) |
| Next bell rule | Earliest enabled match strictly after the current minute today, then future eligible days. | functions 0x7c8140, 0x7c82e0 and 0x7c8540 (src/schedule.rs next_bell) |
| Calendar rules | Skip student-free dates and dates outside configured terms. Term end uses Short Day. | function 0x7eb4d0 (src/school_calendar.rs SchoolCalendar::day_on) |
| Default search horizon | 7 days | function 0x7eac80 (src/school_calendar.rs SchoolCalendar::search_ranges) |
| Starter bell times | 09:00, 10:30, 11:00, 12:30, 13:30, 15:30 | function 0x7aea30 (src/schedule.rs examples) |
| Starter bell repeat mask | 31 | function 0x7a9d40 (src/schedule.rs weekday_bell) |
| Starter bell sound indexes | 6 for every bell | owner request, 0.1.7 (originally 0, 1, 0, 0, 0, 2 in function 0x7aea30) |
| Sound choices | Warm chime, Bright bell, Double tone, School bell, Doorbell, Church bell, Australian school bell, No sound | functions 0x7a87c0 and 0x7ab220 (Sound::name and schedule::wave); Australian school bell added by owner request, 0.1.7 |
| Manual bell sound | Australian school bell | owner request, 0.1.7 (originally Warm chime in functions 0x7a7860 and 0x7b7a60) |
| Default emergency sound | Australian evacuation tone, 5.5 s, repeated until stopped | owner request, 0.1.7 (assets/australian-evacuation-tone.wav) |
| Sample rate | 22050 Hz | function 0x7a9e70 and 0x7c8980 (src/schedule.rs synthesize_wave) |
| Synthesized length | 1.5 seconds | function 0x7a9e70 and 0x7c8980 (src/schedule.rs synthesize_wave) |
| Warm chime notes | 523.25 Hz at 0 s; 783.99 Hz at 0.26 s | function 0x7a9e70 and 0x7c8980 (src/schedule.rs synthesize_wave) |
| Bright bell notes | 880 Hz at 0 s; 1318.5 Hz at 0.15 s | function 0x7a9e70 and 0x7c8980 (src/schedule.rs synthesize_wave) |
| Double tone notes | 659.3 Hz at 0 s and 0.45 s | function 0x7a9e70 and 0x7c8980 (src/schedule.rs synthesize_wave) |
| Synthesis envelope | min(180t, 1) × exp(-5t), with partial at 2.01× frequency and relative amplitude 0.24; output scaled by 9000 | function 0x7a9e70 and 0x7c8980 (src/schedule.rs synthesize_wave) |
| Schedule format | 11 | function 0x7af5c0 (src/schedule.rs serialize) |
| Schedule file | %ProgramData%/Bell Scheduler/Config/schedule.txt | service.rs default_schedule_path |
| Ordinary day index | (Monday-based weekday index + day offset) mod 7 | function 0x7a8eb0 (Clock::scheduled_day) |
| Free-day search extension | 7 days per student-free date | function 0x7eac80 (SchoolCalendar::search_ranges) |
| Simultaneous ring order | Play due bells in schedule order within a batch. | functions 0x7a9180 and 0x7a7c80 (Ringer::due and desktop update) |

Minutes are stored as hour × 60 + minute. Monday is bit zero and Sunday is bit six. Short Day is bit seven. An entry can repeat on ordinary days as well as Short Day by selecting multiple day bits.

The rebuild now applies a saved manual Short Day only when the lookup is for the current date. The original’s separate term-end rule still applies when looking ahead. Versions before v6 receive the mid-morning and lunch return bells if those weekday times are absent. The data stays compatible with the original v11 schedule format.

The original Linux player tries PulseAudio and uses ALSA if launching it fails, as seen in `play_one` at `0x7aec80`. The rebuild also tries PipeWire and falls back after player errors. The three sampled bell sounds are the supplied CC0 WAV files. The rebuild uses a simple bell symbol and fits the controls to shorter windows.

## Separate remote outputs
Original path unavailable in this workspace. Prior addresses above are inherited, not independently verified. New Barix behavior follows Barix Streaming Client v3.22, section 6. Each IPv4 multicast group or unit gets a separate copy of the same stream. Windows clients retain BSA1.

- RTP L16 payload type = 10 (Rtp::packet and Remote::output)
- sample rate in Hz = 44100 (Rtp::packet and Remote::output)
- stereo channels = 2 (Rtp::packet and Remote::output)
- timestamp increment in frames = 220 (Rtp::packet and Remote::output)
- RTP packet bytes = 892 (Rtp::packet and Remote::output)
- sample byte order = big endian (Rtp::packet and Remote::output)
## Desktop executable verification, 21 December 2026

The named build script is missing. The installed desktop shortcut selects the earlier Linux executable SHA-256 bdbaee9f70506496c9feb5c60285370e02e7d3f139cadc386781dc73154222da. Its project and the supplied pre-change package have matching revision 2 checksum records. This is evidence for that Linux version only. Earlier tables describe other binaries.

Deep mode timed out on the whole executable. Ghidra decompiled 11 byte-verified function sections at unchanged ELF addresses in analysis target t_85ab423df6eb. The browser dispatch needed a second entry at the length check. Original symbols, disassembly, read-only data and matching Rust source supplied call names and external constants missing from the sections. Barix RTP is an extension and shares the original PCM timing.

- 0xb3bdd0 — file and microphone channels = 2. Interleaved signed 16-bit little-endian PCM. Microphone 0xb3b250 and file both use format string 0x428f98.
- 0xb3b570 — local playback with remote = True. With clients, split decoded audio between local playback and the packet worker.
- 0x9d9b40 — Windows packet bytes = 888. 8-byte header plus 880 PCM bytes. BSA1 at 0x41c3dc followed by a little-endian 32-bit sequence number.
- 0x9d9b40 — frames per packet = 220. Advance the sent frame count by 0xdc after each packet.
- 0x9d9b40 — remote sample rate in Hz = 44100. Target elapsed seconds = sent frames / 44100 (double at 0x41ac40). Sleep only for positive remaining time.
- 0xa34928 — browser client list byte limit = 3000. Desk::web_action (0xa30dd0) compares length with 0xbb8 at 0xa34930. Larger inputs reach error at 0xa34956.
- 0xb394f0 — unique client addresses = True. Trim lines, skip blanks, parse socket addresses, reject port zero and unspecified IPs, sort and deduplicate. Helpers 0xb01a10 and 0xaf87a0.
- 0x9f2280 — short day bit index = 7. Exclude free dates and dates outside configured terms. Final term day or manual Short Day today selects index 7. Otherwise Monday is index 0.
- 0x9f2530 — no-term inclusive horizon in days = 7 * (1 + free date count). Search from today through the horizon, or within configured term ranges.
- 0xa8ff50 — today requires strictly later time = True. Require enabled and nonzero days & (1 << index). On the current date require bell minute > current minute.

## Q-SYS extension

The desktop configures the Core under Remote audio → Q-SYS zones. Feed Linux default playback into a dedicated Core input. Give each destination a separate mute on that input, initially muted. Map every destination by the exact Named Control identifier. Never use a room master mute. Use an isolated trusted network. Optional credentials are stored locally in plaintext and excluded from backups. A settings import preserves the receiving machine's Core configuration.

Check controls reads the mutes without changing them. The browser can edit selections after the desktop enables routing. Scheduled routes are keyed by name and clock time, so matching entries share a route. Recheck custom selections after edits. A missing override inherits the defaults. No checked zones means every mapped Q-SYS path is muted. Local playback, Windows and Barix destinations are independent of the zone selection.

The QRC client uses null-terminated JSON-RPC on TCP 1710 by default. It checks all controls, mutes excluded destinations first, opens selected paths, then reads all states back. An unavailable Core, invalid mapping, conflicting playback lock or failed verification blocks playback, including emergency playback. On completion the scheduler attempts to mute all mapped paths again. Configure a Core-side fail-safe for connection loss. This is named-control routing, without PA Router discovery, page arbitration or a Q-LAN audio transmitter.

Protocol reference [Q-SYS Remote Control](https://q-syshelp.qsc.com/q-sys_7.0/content/external_control/Q-SYS_Remote_Control/QRCDocumentation.pdf).

## Barix management extension

Use Remote audio → Barix. Destinations are RTP addresses. Devices are separate management IP addresses. Set each receiver to listen to the matching RTP address and port. A new route defaults to every configured destination. A custom selection is restricted to the saved addresses for that sound. An empty selection sends no Barix packets. All listeners in a multicast group hear that stream. Use distinct groups for independently selectable areas. Bell assignments use name and minute. Browser microphone audio follows the microphone route. The local desktop microphone uses the Linux playback path.

The [IP Audio Client API](https://help.barix.com/exstreamer4xx/ip-audio-client-api) uses HTTP or HTTPS and an optional X-API-Key. Use HTTPS with a trusted device certificate. Keys are retained only in the selected editor session. Source configuration can contain sensitive settings. Protect any copies. Save remote audio stores routing and receiver profiles. Direct receiver changes are sent immediately after confirmation and Cancel cannot undo them. Monitor refreshes every 10 seconds while the receiver panel is displayed.

The [Streaming Client manual, section 3](https://help.barix.com/__attachments/7092274632/streaming_client_technical_documentation_v3_22.pdf) documents legacy CGI. A successful HTTP response does not guarantee playback. Use the device interface for password-protected legacy commands, proprietary functions, firmware updates and configuration outside the supported APIs. Do not rely on this integration for emergency delivery without commissioning and independent testing.

## 3CX phone paging

The supplied BarixPaging C# project is a separate SIP gateway. The Rust implementation uses the original source rules below. This feature is under Remote audio → Barix → Phone paging. Use Save phone settings separately from the normal destination profiles. Import accepts the Windows config.json and adjacent menu.wav and tone.wav. Windows protected passwords cannot be transferred. Enter a new session password before starting. This gateway runs in the desktop process until stopped or closed. There is no separate Windows service or password database. The scheduler's authenticated browser can show status and stop the active call when served by this desktop.

- Configuration.cs, ConfigRules. Default registrar 5060, extension 7900, listen 5070, RTP 31000, registration interval 120 seconds. Supply site-specific domain, trusted PBX addresses and local address. Accept up to ten location digits. Zero includes all enabled units only for callers explicitly allowed to select zero. Empty caller lists grant no access. Receiver ports are even unicast ports starting at 1024, default 5004.
- Gateway.cs, OnRequestAsync. Trust only specified PBX addresses and allow one paging session or test at once. The Linux implementation requires PBX-anchored RTP from the negotiated port, SIP over UDP and PCMU with RFC 4733 telephone events. Registration uses MD5 Digest when challenged. Keep this on a private voice network.
- PhoneScript.cs and Prompts.cs. Substitute sorted locations into the menu and number and name into each option. Use Linux offline voices or recordings converted to mono 8 kHz PCM. Limit tones to ten seconds and messages to three minutes.
- PagingCall.cs. Star repeats the menu. Three failed choices end the call. Allow ten seconds after the menu by default. Send ready to the caller, then optional chime to receivers. End at hangup, revocation or page limit (default 180 seconds).
- Audio.cs. Encode 160 samples per 20 ms RTP packet with static payload 0. Multiply sample amplitude by global percent times device percent divided by 10000. Default levels 70 and 100. Chime has 6400 samples, 660 Hz then 880 Hz, each 320 ms, second note starts at 400 ms. Attack 15 ms, release 30 ms, amplitude 6500.

## Redback contact integration

The [A 4500C manual, page 7](https://download.altronics.com.au/files/instructions_A4500C.pdf#page=7) describes the remote Bell contact. This integration requires a dedicated [Shelly Plus 1 with dry contacts](https://www.shelly.com/blogs/documentation/what-is-the-difference-between-shelly-plus-1-and-shelly-plus-1pm) on a trusted local network. Have the installer verify compatibility, bell-only operation and independent automatic release. Do not use an alarm output. This does not program the proprietary Redback network adapter.

Remote audio → REDBACK checks the relay status before ringing and after release using the [Shelly Switch API](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Switch/). For Digest authentication set BELL_REDBACK_PASSWORD in the environment of the process running the scheduler, including the service if used. The timer web link is optional for units with a browser interface. The relay address is separate.

Pulse duration is a scheduler setting, default one second. The relay runs its own flip-back timer. Simultaneous matching bells send one pulse. Overlapping requests during a pulse are suppressed. The selection follows name and time. Recheck after schedule changes. No sound allows relay-only events. Previews do not activate the relay. Existing Redback settings stay local when importing a backup.
