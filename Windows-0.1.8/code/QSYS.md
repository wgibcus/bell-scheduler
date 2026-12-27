# Q-SYS in Bell Scheduler

## First connection

1. Have the installer deploy a design with approved Named Components, Named Controls and PA destinations. Keep the Core and scheduler on a trusted, restricted network. QRC and ECP use plain TCP. Do not forward their ports to the internet.
2. Open **Remote audio → Q-SYS → Manage Q-SYS → Administration**. Give each Core a site name and IP address. Append a port only for a custom port. QRC defaults to 1710. ECP defaults to 1702. Use a restricted Core account. Manager passwords, PINs and Reflect tokens stay in process memory. Clear them or exit after use.
3. Enter any individual Named Control IDs that the design exposes separately, one per line. Choose **Connect & discover**. Inspect status, design identity and warnings in Monitoring and Diagnostics. Check that this is the intended active design before enabling commands. A standby Core is for observation.
4. Search Inventory for a component or control. Give controls friendly names to pin them to Dashboard. **Save profiles** persists the profiles, polling intervals, destinations and aliases. **Export profiles** writes exchange.json in the folder shown in Administration. Review any imported file before connecting. Save after importing.
5. The manager starts read-only. Enable live commands only when authorised. Review the command and Core before confirming. Closing the manager disables interactive writes. Existing automatic schedules, alarms and the regular scheduler interface remain independent. For a silent commissioning test, pause the schedule, check upcoming drills and isolate real outputs first.

## Selecting destinations

**Paging** uses the Core PA Router. It lists reported zone numbers and manual mappings from Administration. Enter one assignment per line, such as `2 = Junior classrooms`. All listed selects just the listed zone numbers. A manual label does not establish availability. For voice, select the commissioned station input on the Core. For recordings, use a filename already in the Core Messages directory. A local upload does not copy a file to the Core. Priority zero disables submission. Use only priorities assigned by the site commissioning engineer. The application does not arbitrate emergencies, change the PA Router design or certify delivery. Check the Core event log for completion.

**Remote audio → Q-SYS** is the existing scheduler connection, independent of management profiles. It uses a dedicated audio input and named mute controls. The scheduler stores its optional credentials in the local settings file in plaintext. Restrict file access. It does not export that password. For a scheduled Core recording, select a specific bell, enter its message, numeric PA destinations and commissioned priority, then confirm automatic paging and save. This replaces normal playback for the matching non-silent bell, including local and network outputs. The separate named mute switch does not disable an approved PA message. Uncheck automatic paging to restore ordinary playback. Bells sharing a time and name share a rule. Review assignments after renaming bells, changing Core addresses, importing schedules or replacing designs. Submission failure does not trigger fallback audio.

## Scope and limitations

- QRC discovers exposed components and their control metadata on connection. Reconnect after design changes. Firmware and hardware fields appear only when returned. Audio and video filters use names and types. Use Inventory if a filter misses a component. Control changes use polled change groups. Failed subscriptions may leave initial values on screen. The editor accepts documented method parameters and cannot guarantee firmware support.
- ECP polls configured Named Controls, reports observed changes and supports value, string and trigger commands. ECP and manually entered IDs do not identify write permissions. The Core enforces them. The local list of profiles is manually registered. There is no LAN-wide discovery or automatic failover.
- Reflect uses a separate bearer token and curl for read-only HTTPS requests on demand. Enter the relative resource path from the organisation's supported API specification. Inventory, faults and history depend on that service. There is no historical database, background cloud sync or automatic device provisioning.
- Core management runs in the desktop app. The existing staff browser handles school scheduling and audio. Advanced administration is local. The OS user controls access to the desktop. The API roles below do not replace the existing browser password. Event history is session-only, up to 300 recent entries per Core. Export diagnostics before closing. Reports may contain site-specific information. Keep them private.
- Full firmware coverage, automated design deployment, persistent user directories, comprehensive AV automation and life-safety operation are outside this build. No physical device compatibility has been established.

## Internal API

Enable the desktop's HTTPS browser service on a restricted network with a trusted certificate. Use **Administration → HTTPS API access** to issue a one-hour token for a named session. Copy it once into a server-side client, then hide it. Keep it out of browser scripts, URLs and logs. Revoke it when finished. Sessions use in-memory token digests and expire on restart. A separate background service does not share desktop sessions.

Send a JSON body in an HTTPS POST to `/api/av` with `Authorization: Bearer <token>` and `Content-Type: application/json`. Maximum request size is 32 KiB. Omit Origin for server clients or use the matching HTTPS origin. Re-read device indexes after adding, removing or importing profiles.

| Action | Additional fields | Access |
|---|---|---|
| devices | none | All roles. Lists registered profiles |
| schedule | none | All roles. Returns bell times in local minutes and day masks |
| status, inventory, controls | device | All roles. Current cached data |
| events | device | Administrator. Poll recent events |
| set, set_volume, route | device, component, name, value | Operator for pinned controls only, administrator for mapped writable controls |
| page | device, zones, message | Administrator. Reported numeric destinations and configured priority |

A monitor can read, an operator can propose pinned changes and an administrator can also propose pages. Device registration, schedule editing and profile imports use the app. Commands require an active connection, enabled live commands and desktop confirmation. Success for a proposed write means pending review only. Check state after confirmation. No public remote shell, continuous event stream or unattended API writes are provided.

Example request bodies

```json
{"action":"devices"}
```
```json
{"action":"set_volume","device":0,"component":"Junior","name":"gain","value":-20}
```

Use the installed control's native units and limits. For a Named Control omit component. Authentication failures and forbidden actions return HTTP 401 or 403. HTTP 503 indicates service unavailability.

## Official references

[QRC commands](https://help.qsys.com/Content/External_Control_APIs/QRC/QRC_Commands.htm) · [PA Router](https://help.qsys.com/Content/External_Control_APIs/QRC/PARAPI.htm) · [ECP](https://help.qsys.com/Content/External_Control_APIs/ECP/ECP_Commands.htm) · [Reflect](https://help.qsys.com/Content/Reflect/API_Example.htm)
