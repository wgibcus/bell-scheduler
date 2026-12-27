'use strict';

const clock = document.querySelector('[data-clock]');
if (clock) {
  const start = performance.now();
  const hostTime = Number(clock.dataset.clock) * 1000;
  const formatter = new Intl.DateTimeFormat('en-GB', {
    timeZone: 'UTC', day: 'numeric', month: 'short', year: 'numeric',
    hour: '2-digit', minute: '2-digit', second: '2-digit',
  });
  const update = () => {
    clock.textContent = formatter.format(new Date(hostTime + performance.now() - start)).replace(',', '');
  };
  update();
  setInterval(update, 1000);
}

const filter = document.querySelector('#day-filter');
if (filter) {
  const rows = Array.from(document.querySelectorAll('[data-days]'));
  const empty = document.querySelector('#empty-schedule');
  const filterRows = () => {
    const day = filter.value;
    let visible = 0;
    for (const row of rows) {
      row.hidden = day !== 'all' && !(Number(row.dataset.days) & (1 << Number(day)));
      if (!row.hidden) visible++;
    }
    if (empty) empty.hidden = visible > 0;
  };
  try { filter.value = sessionStorage.getItem('bell.day') || 'all'; } catch { filter.value = 'all'; }
  if (!filter.value) filter.value = 'all';
  filter.addEventListener('change', () => {
    try { sessionStorage.setItem('bell.day', filter.value); } catch { /* The filter still works on this page. */ }
    filterRows();
  });
  filterRows();
}

const uploader = document.querySelector('#upload-tracks');
if (uploader) {
  uploader.hidden = false;
  const status = uploader.querySelector('[role=status]');
  const submit = uploader.querySelector('button');
  const picker = uploader.querySelector('input');
  const statusKey = 'bell.uploadStatus';
  try {
    status.textContent = sessionStorage.getItem(statusKey) || '';
    sessionStorage.removeItem(statusKey);
  } catch { /* Uploads work when browser storage is unavailable. */ }
  uploader.addEventListener('submit', async event => {
    event.preventDefault();
    const files = Array.from(picker.files);
    if (!files.length) return;
    submit.disabled = true;
    let added = 0;
    const errors = [];
    try {
      for (const [index, file] of files.entries()) {
        status.textContent = `Adding ${index + 1} of ${files.length}…`;
        const reply = await fetch('/upload', {
          method: 'POST',
          headers: {'Content-Type': 'application/octet-stream', 'X-Bell-Filename': encodeURIComponent(file.name)},
          body: file,
        });
        if (reply.status === 401) throw new Error('Sign in again to upload music.');
        if (reply.ok) added++;
        else errors.push(`${file.name}: ${await reply.text()}`);
      }
    } catch (error) {
      errors.push(error.message);
    }
    status.textContent = [added ? `Added ${added} to the playlist.` : '', ...errors].filter(Boolean).join(' ');
    submit.disabled = false;
    picker.value = '';
    if (added) {
      try { sessionStorage.setItem(statusKey, status.textContent); }
      catch { if (errors.length) return; }
      location.hash = 'playlist';
      location.reload();
    }
  });
}

function openSettings(id) {
  if (id === 'terms' || id === 'remote-audio') {
    const settings = document.getElementById(id)?.querySelector('details');
    if (settings) settings.open = true;
  }
}

document.querySelectorAll('[data-open]').forEach(link => {
  link.addEventListener('click', () => openSettings(link.dataset.open));
});
openSettings(location.hash.slice(1));

const live = document.querySelector('#live-announcement');
if (live) {
  const button = live.querySelector('button');
  const buttonLabel = button.querySelector('span');
  const status = live.querySelector('[role=status]');
  let current;

  function post(session, route, pcm) {
    const headers = {'X-Bell-Live': session.owner};
    if (pcm) headers['Content-Type'] = 'application/octet-stream';
    const request = new AbortController();
    const timer = setTimeout(() => request.abort(), 2600);
    return fetch('/live/' + route, {
      method: 'POST', headers, body: pcm, keepalive: route === 'stop',
      signal: request.signal,
    }).then(async reply => {
      if (reply.status === 204) return;
      if (reply.status === 401 || reply.redirected) {
        throw new Error('Sign in again to make a live announcement.');
      }
      if (reply.headers.get('content-type')?.startsWith('text/plain')) {
        throw new Error(await reply.text());
      }
      throw new Error('Bell Scheduler could not process the microphone request.');
    }).finally(() => clearTimeout(timer));
  }

  function stop(session, message) {
    if (current !== session) return;
    current = undefined;
    session.stream?.getTracks().forEach(track => track.stop());
    session.context?.close().catch(() => {});
    if (session.requested) post(session, 'stop').catch(() => {});
    buttonLabel.textContent = 'Live announcement';
    button.classList.remove('danger');
    status.textContent = message;
  }

  async function sendAudio(session) {
    if (session.sending) return;
    session.sending = true;
    try {
      while (current === session && session.pending.length) {
        await post(session, 'audio', session.pending.shift());
        if (current === session && !session.live) {
          session.live = true;
          status.textContent = 'Microphone live. Keep this page open while speaking.';
        }
      }
    } catch (error) {
      stop(session, error.name === 'AbortError' || error instanceof TypeError
        ? 'The microphone connection was interrupted. Try again.' : error.message);
    } finally {
      session.sending = false;
    }
  }

  button.addEventListener('click', async () => {
    if (current) {
      stop(current, 'Announcement stopped.');
      return;
    }
    if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) {
      status.textContent = 'Your browser needs to trust the Bell Scheduler HTTPS certificate before it can use the microphone.';
      return;
    }
    const AudioContext = window.AudioContext || window.webkitAudioContext;
    if (!AudioContext || !window.AudioWorkletNode) {
      status.textContent = 'This browser does not support live microphone announcements. Try an up-to-date browser.';
      return;
    }
    const owner = Array.from(crypto.getRandomValues(new Uint8Array(16)),
      byte => byte.toString(16).padStart(2, '0')).join('');
    const session = {owner, pending: []};
    current = session;
    buttonLabel.textContent = 'Stop announcement';
    button.classList.add('danger');
    status.textContent = 'Allow microphone access to start the announcement.';
    try {
      session.context = new AudioContext();
      // Resume during the tap, including on mobile browsers that require it.
      const resumed = session.context.resume().then(() => true, () => false);
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: {channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: false},
      });
      if (current !== session) {
        stream.getTracks().forEach(track => track.stop());
        return;
      }
      session.stream = stream;
      if (!await resumed) throw new Error('Could not start microphone audio in this browser.');
      stream.getAudioTracks().forEach(track => track.addEventListener('ended', () => {
        stop(session, 'The microphone disconnected.');
      }));
      await session.context.audioWorklet.addModule('/live-worklet.js');
      if (current !== session) return;
      session.requested = true;
      status.textContent = 'Connecting to Bell Scheduler…';
      await post(session, 'start');
      if (current !== session) {
        post(session, 'stop').catch(() => {});
        return;
      }
      const input = session.context.createMediaStreamSource(stream);
      const worklet = new AudioWorkletNode(session.context, 'bell-microphone');
      worklet.port.onmessage = event => {
        if (current !== session) return;
        if (session.pending.length >= 2) session.pending.shift();
        session.pending.push(event.data);
        sendAudio(session);
      };
      worklet.onprocessorerror = () => stop(session, 'The browser stopped processing microphone audio.');
      input.connect(worklet).connect(session.context.destination);
    } catch (error) {
      const message = {
        NotAllowedError: 'Allow microphone access in your browser and make sure it trusts the Bell Scheduler HTTPS certificate.',
        NotFoundError: 'No microphone was found on this device.',
        NotReadableError: 'Could not open this device’s microphone. Check whether another app is using it.',
        AbortError: 'Bell Scheduler did not respond. Try again.',
      }[error.name] || error.message;
      stop(session, message);
    }
  });

  function stopOnLeave() {
    if (current) stop(current, 'Announcement stopped because you left the page.');
  }
  window.addEventListener('pagehide', stopOnLeave);
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) stopOnLeave();
  });
}

const bellEditors = Array.from(document.querySelectorAll('[data-bell-editor]'));
function connectBellUpload(editor, add, picker, status, endpoint, field, label) {
  add.hidden = false;
  add.addEventListener('click', () => picker.click());
  picker.addEventListener('change', async () => {
    const file = picker.files[0];
    if (!file) return;
    const buttons = Array.from(editor.querySelectorAll('button'));
    buttons.forEach(button => { button.disabled = true; });
    status.hidden = false;
    status.textContent = `Adding ${label}…`;
    try {
      const reply = await fetch(endpoint, {
        method: 'POST',
        headers: {'Content-Type': 'application/octet-stream', 'X-Bell-Filename': encodeURIComponent(file.name)},
        body: file,
      });
      if (reply.status === 401) throw new Error(`Sign in again to add the ${label}.`);
      if (!reply.ok) throw new Error(await reply.text());
      const name = await reply.text();
      const value = 'file:' + name;
      for (const form of bellEditors) {
        const select = form.elements.namedItem(field);
        if (!select) continue;
        if (!Array.from(select.options).some(option => option.value === value)) {
          select.add(new Option(name, value));
        }
        if (form === editor) select.value = value;
      }
      status.textContent = 'Audio added and selected.';
    } catch (error) {
      status.textContent = error.message;
    } finally {
      buttons.forEach(button => { button.disabled = false; });
      picker.value = '';
    }
  });
}

for (const editor of bellEditors) {
  connectBellUpload(editor, editor.querySelector('[data-add-bell-sound]'),
    editor.querySelector('[data-bell-audio]'), editor.querySelector('[data-bell-sound-status]'),
    '/upload-bell-sound', 'sound', 'bell sound');
  const music = editor.querySelector('[data-before-music]');
  if (!music) continue;
  const source = editor.elements.music_source;
  const file = music.querySelector('[data-specific-music]');
  const minutes = music.querySelector('[data-music-minutes]');
  const showSource = () => {
    file.hidden = source.value !== 'file';
    minutes.hidden = source.value === 'off';
    editor.elements.music_minutes.disabled = minutes.hidden;
  };
  source.addEventListener('change', showSource);
  showSource();
  connectBellUpload(editor, music.querySelector('[data-add-before-music]'),
    music.querySelector('[data-before-music-file]'), music.querySelector('[data-before-music-status]'),
    '/upload-before-music', 'music_file', 'music file');
}

for (const form of document.querySelectorAll('[data-drill-form]')) {
  const type = form.elements.kind;
  const spoken = form.elements.spoken;
  let defaultMessage = type.selectedOptions[0].dataset.message;
  type.addEventListener('change', () => {
    const nextMessage = type.selectedOptions[0].dataset.message;
    if (spoken.value === defaultMessage) spoken.value = nextMessage;
    defaultMessage = nextMessage;
  });
}
if (location.hash === '#drills') document.querySelector('#drills')?.setAttribute('open', '');

if (location.hash === '#bell-settings') document.querySelector('#bell-settings')?.setAttribute('open', '');

const emergencySettings = document.querySelector('#emergency-settings');
if (emergencySettings) {
  const list = emergencySettings.querySelector('[data-announcements]');
  const template = emergencySettings.querySelector('[data-announcement-template]');
  const add = emergencySettings.querySelector('[data-add-announcement]');
  const limit = Number(list.dataset.limit);
  add.hidden = false;
  add.disabled = list.childElementCount >= limit;
  add.addEventListener('click', () => {
    if (list.childElementCount >= limit) return;
    const fields = template.content.cloneNode(true);
    const name = fields.querySelector('input[name=name]');
    list.append(fields);
    name.focus();
    add.disabled = list.childElementCount >= limit;
  });
  if (location.hash === '#emergency-settings') emergencySettings.open = true;
}

const settingsTransfer = document.querySelector('.settings-transfer');
if (settingsTransfer) {
  const button = settingsTransfer.querySelector('[data-import-settings]');
  const fileInput = settingsTransfer.querySelector('[data-settings-file]');
  const status = settingsTransfer.querySelector('[data-transfer-status]');
  button.hidden = false;
  button.addEventListener('click', () => fileInput.click());
  fileInput.addEventListener('change', async () => {
    const file = fileInput.files[0];
    if (!file) return;
    status.hidden = false;
    status.textContent = 'Importing settings…';
    button.disabled = true;
    try {
      const reply = await fetch('/import-settings', {
        method: 'POST',
        headers: {'Content-Type': 'application/octet-stream'},
        body: file,
      });
      if (reply.status === 401) throw new Error('Sign in again to import settings.');
      if (reply.status !== 204) throw new Error(await reply.text());
      status.textContent = 'Settings imported. Refreshing the page may require signing in again.';
      location.reload();
    } catch (error) {
      status.textContent = error.message;
    } finally {
      button.disabled = false;
      fileInput.value = '';
    }
  });
}

const fillTermDates = document.querySelector('[data-fill-terms]');
if (fillTermDates) {
  const region=fillTermDates.form.elements.region;
  region.onchange=()=>{document.getElementById('term-source').href=region.selectedOptions[0].dataset.source;};
  fillTermDates.hidden = false;
  fillTermDates.addEventListener('click', async () => {
    const form = fillTermDates.form;
    const status = form.querySelector('[data-term-fill-status]');
    fillTermDates.disabled = true;
    status.textContent = 'Fetching school term dates…';
    try {
      const reply = await fetch('/fill-term-dates', {method: 'POST',body:new URLSearchParams({region:region.value})});
      if (!reply.ok) throw new Error(reply.status === 401 ? 'Sign in again to fill term dates.' : await reply.text());
      const dates = await reply.json();
      dates.forEach(([start, end], index) => {
        form.elements.namedItem('start' + index).value = start;
        form.elements.namedItem('end' + index).value = end;
      });
      status.textContent = 'Dates filled. Select Save term dates to apply them.';
    } catch (error) {
      status.textContent = error.message;
    } finally {
      fillTermDates.disabled = false;
    }
  });
}

const kokoroInstall = document.querySelector('[data-kokoro-install]');
if (kokoroInstall) {
  const button = kokoroInstall.querySelector('button');
  const status = kokoroInstall.querySelector('[role=status]');
  let timer;
  async function pollKokoro() {
    try {
      const reply = await fetch('/kokoro-status', {method: 'POST'});
      if (!reply.ok) throw new Error('Could not check Kokoro setup. Refresh or sign in again.');
      const state = await reply.json();
      if (state.available) {
        const settings = kokoroInstall.closest('details');
        const template = settings.querySelector('[data-announcement-template]');
        const menus = [
          ...settings.querySelectorAll('select[name=voice]'),
          ...template.content.querySelectorAll('select[name=voice]'),
        ];
        for (const menu of menus) {
          for (const [voice, name] of state.voices) {
            if (!Array.from(menu.options).some(option => option.value === String(voice))) {
              menu.add(new Option(name, voice));
            }
          }
        }
        button.hidden = true;
        status.textContent = 'Kokoro is ready. Choose Emma or George in the voice list.';
      } else if (state.installing) {
        status.textContent = 'Downloading and checking Kokoro voices…';
        timer = setTimeout(pollKokoro, 2000);
      } else {
        status.textContent = state.error || 'Kokoro setup did not complete.';
        button.disabled = false;
      }
    } catch (error) {
      status.textContent = error.message;
      button.disabled = false;
    }
  }

  kokoroInstall.addEventListener('submit', async event => {
    event.preventDefault();
    clearTimeout(timer);
    button.disabled = true;
    status.textContent = 'Starting Kokoro setup…';
    try {
      const reply = await fetch('/install-kokoro', {method: 'POST', redirect: 'manual'});
      if (reply.type !== 'opaqueredirect' && !reply.ok) {
        throw new Error('Could not start Kokoro setup. Refresh or sign in again.');
      }
      await pollKokoro();
    } catch (error) {
      status.textContent = error.message;
      button.disabled = false;
    }
  });

  if (button.disabled) pollKokoro();
}

const manualBell = document.querySelector('[data-manual-bell]');
if (manualBell) {
  const button = manualBell.querySelector('button');
  let sending = false;
  let checking = false;
  let version = 0;
  async function checkBell() {
    if (sending || checking || document.hidden) return;
    checking = true;
    const previous = version;
    try {
      const reply = await fetch('/ring-status', {method: 'POST'});
      if (!reply.ok) return;
      const ringing = await reply.text();
      if (version !== previous || !['true', 'false'].includes(ringing)) return;
      manualBell.action = ringing === 'true' ? '/stop-ring' : '/ring';
      button.textContent = ringing === 'true' ? 'Stop bell ringing' : 'Ring bell now';
      button.className = ringing === 'true' ? 'danger' : 'primary';
    } catch { /* The next check will retry. */ }
    finally { checking = false; }
  }

  manualBell.addEventListener('submit', async event => {
    if (sending) { event.preventDefault(); return; }
    event.preventDefault();
    sending = true;
    version++;
    button.disabled = true;
    const action = manualBell.action;
    try {
      const reply = await fetch(action, {method: 'POST', redirect: 'manual'});
      if (reply.type === 'opaqueredirect' || reply.ok) {
        const starting = new URL(action).pathname === '/ring';
        manualBell.action = starting ? '/stop-ring' : '/ring';
        button.textContent = starting ? 'Stop bell ringing' : 'Ring bell now';
        button.className = starting ? 'danger' : 'primary';
      } else if (reply.status === 401) {
        location.reload();
      } else {
        button.title = 'Could not change bell playback.';
      }
    } catch {
      button.title = 'Bell Scheduler could not be reached. Try again.';
    } finally {
      sending = false;
      button.disabled = false;
    }
  });
  setInterval(checkBell, 1000);
}
