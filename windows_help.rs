use super::{send, set_text, Handle};

const FILE_LOCATIONS: &str = "Where files are saved";

pub(super) const TOPICS: &[(&str, &str)] = &[
    (
        "Getting started",
        "1. Select New bell. Enter a name and a 24-hour time, such as 15:30 for 3:30 pm.
2. Select the days it should ring. Leave Bell enabled checked, choose a Bell sound, and select Preview to hear it.
3. Select Save bell, then check Schedule active. The banner shows the next bell using this computer’s local time.

Select Ring bell now to test the default chime and speaker volume. Keep Bell Scheduler running to ring on time.

With Minimise to system tray checked, minimising hides the window by the Windows clock. Select the bell icon there to reopen it. Closing the app or choosing Exit from the tray stops scheduling.",
    ),
    (
        "Weekly schedule and Short Day",
        "Use All days or the day dropdown to filter the list. Double-click a bell to edit it. Select Save bell to apply changes, Cancel to discard them, or Delete bell and confirm to remove it.

Clear Bell enabled to skip one bell while keeping it in the list. Clear Schedule active to pause scheduled bells and their music. Turn it back on to resume.

To set up a shortened day, assign bells to Short Day in the editor. A bell can belong to regular days and Short Day. Check Use Short Day today to run the Short Day bells in place of today’s regular bells. The usual schedule returns at midnight. Clear the checkbox to switch back sooner.",
    ),
    (
        "Bell sounds and music",
        "In the bell editor, pick a built-in Bell sound, select Choose audio… to use your own file, or pick No sound for a silent bell.

Under Music playlist, select Add audio… to add one or more tracks. To take a track out of the playlist, select it and choose Remove track. Windows accepts MP3, WAV, WMA and MIDI files it can play.

To play music before a bell, edit it, check Play playlist before bell, enter 1 to 120 minutes, and save. Music stops at the bell time.

Play music now uses the playlist duration from the next scheduled bell. That bell needs playlist music enabled. Select Stop music to end manual playback.",
    ),
    (
        "Emergency controls",
        "The Emergency panel has a separate alarm and four spoken announcements. Select Emergency alarm to play the alarm. Select an announcement button to speak its saved message through this computer’s speakers.

Select Settings… in the Emergency panel to configure the controls. Choose audio… sets a custom alarm, and Reset restores the built-in sound. For each announcement, enter its button name and spoken message and choose a voice. Select Save settings to apply the changes.

Using an emergency control during music before a bell stops that music and skips the associated bell.",
    ),
    (
        "Browser access",
        "Select Open browser under Browser settings to edit your schedule on this PC. Browser changes are saved to the same schedule and playback stays on this PC.

To connect another device on your trusted local network, enter the same password of at least 12 characters in both boxes and select Save password and open. On the other device, open the address shown under Browser settings and sign in.

If that device cannot connect on a private or domain network, select Allow through firewall and approve the Windows prompt. If port 8214 is in use, enter an unused port, select Save port, and use the updated address. If needed, allow the new port through the firewall too.

Select Turn off browser access to stop access until you turn it on again.",
    ),
    (
        FILE_LOCATIONS,
        "Your schedule and imported audio are saved in %ProgramData%\\Bell Scheduler. Paste that path into File Explorer’s address bar to open it. Config holds your schedule and settings, Music holds imported tracks, and Bells holds custom bell and alarm sounds.",
    ),
    (
        "Troubleshooting",
        "If a bell does not ring, check Schedule active, Bell enabled, the selected days, and the 24-hour time. Check whether Use Short Day today is on and whether the sound is set to No sound.

Use Preview in the bell editor to test a sound. Check the Windows output device and volume, and read any message at the bottom of the window. If an audio file is rejected, try a playable WAV or an unprotected MP3.

Select Install Windows service in Help to add the service. It stays stopped after setup. Reopen Bell Scheduler and select Start service next to Allow through firewall to keep bells running when nobody is signed in. The desktop window gives way to the service controls when the service takes over.

Select Stop service in the service window to return to the desktop. You can reopen the service window from the Start menu. To edit the schedule in a browser while the service runs, turn on browser access and save a password before starting the service.",
    ),
    (
        "About Bell Scheduler",
        "Bell Scheduler is released under the GNU General Public License version 3.0 (GPL 3.0).

Acknowledgements: Wayne Gibcus (wayne@gibcus.net).

Licence text: https://www.gnu.org/licenses/gpl-3.0.html",
    ),
];

pub(super) fn show_topic(control: Handle, index: usize) {
    if let Some(&(title, body)) = TOPICS.get(index) {
        let text = if title == FILE_LOCATIONS {
            let mut text = String::new();
            if let Ok(executable) = std::env::current_exe() {
                text.push_str(&format!("The app you opened is here:\n{}\n\n", executable.display()));
            }
            if let Ok(executable) = crate::windows_install::installed_executable() {
                text.push_str(&format!("Windows service setup saves a copy here:\n{}\n\n", executable.display()));
            }
            text.push_str(body);
            text
        } else {
            body.to_owned()
        };
        set_text(control, &text.replace('\n', "\r\n"));
        send(control, 0x00b1, 0, 0); // EM_SETSEL
        send(control, 0x00b7, 0, 0); // EM_SCROLLCARET
    }
}
