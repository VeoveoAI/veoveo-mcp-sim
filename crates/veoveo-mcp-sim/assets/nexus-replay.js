// The browser transports authenticated bytes and binds controls to the Bevy app.
export function selectedTick(params) {
  const ticks = params.getAll('tick');
  if (ticks.length === 0) return 0;
  if (ticks.length !== 1 || !/^(0|[1-9][0-9]*)$/.test(ticks[0])) throw new Error('Invalid tick.');
  const tick = Number(ticks[0]);
  if (!Number.isSafeInteger(tick) || tick > 0xffffffff) throw new Error('Invalid tick.');
  return tick;
}

export function recordingRequest(page) {
  const { origin, pathname, search } = new URL(page);
  if (!/^\/review\/[a-f0-9-]+\/3d$/.test(pathname)) throw new Error('Invalid report address.');
  const params = new URLSearchParams(search);
  if ([...params.keys()].some(key => key !== 'tick')) throw new Error('Invalid report address.');
  const tick = selectedTick(params);
  const recording = new URL(pathname + '/recording', origin);
  recording.searchParams.set('tick', tick);
  return { recording, tick };
}

function retainedReplayUrl(report, tick) {
  const url = new URL(`/review/${report}/3d`, location.origin);
  url.searchParams.set('tick', tick);
  return url.href;
}

function listen(canvas, wasm, seek, play, control) {
  play.addEventListener('click', () => control('toggle'));
  seek.addEventListener('input', () => control('seek', seek.valueAsNumber));
  document.getElementById('zoom-in').addEventListener('click', () => wasm.replay_zoom(-100));
  document.getElementById('zoom-out').addEventListener('click', () => wasm.replay_zoom(100));
  document.getElementById('reset').addEventListener('click', () => wasm.replay_reset_camera());
  let pointer;
  canvas.addEventListener('pointerdown', event => {
    if (event.button !== 0 || pointer !== undefined) return;
    pointer = event.pointerId;
    canvas.focus();
    canvas.setPointerCapture(pointer);
  });
  canvas.addEventListener('pointermove', event => {
    if (event.pointerId === pointer) wasm.replay_orbit(event.movementX, event.movementY);
  });
  canvas.addEventListener('lostpointercapture', () => { pointer = undefined; });
  canvas.addEventListener('wheel', event => {
    event.preventDefault();
    const unit = [1, 16, canvas.clientHeight][event.deltaMode] ?? 1;
    wasm.replay_zoom(event.deltaY * unit);
  }, { passive: false });
  const keys = new Map([
    [' ', 'toggle'], ['ArrowLeft', 'previous'], ['ArrowRight', 'next'],
    ['Home', 'first'], ['End', 'last'], ['PageUp', 'previous-second'],
    ['PageDown', 'next-second'], ['d', 'next-observation'],
  ]);
  document.addEventListener('keydown', event => {
    if (event.target !== canvas && event.target !== document.body) return;
    const action = keys.get(event.key);
    if (action) {
      event.preventDefault();
      control(action);
    } else if (event.key === '+' || event.key === '=' || event.key === '-') {
      event.preventDefault();
      wasm.replay_zoom(event.key === '-' ? 100 : -100);
    }
  });
}

async function viewer(signal) {
  const wasm = await import('./nexus_replay.js');
  signal?.throwIfAborted();
  const url = new URL('./nexus_replay_bg.wasm', import.meta.url);
  await wasm.default({ module_or_path: signal ? new Request(url, { signal }) : url });
  return wasm;
}

export function vehicleInspection(wasm, doc) {
  const parts = JSON.parse(wasm.replay_inspection_parts() ?? '[]');
  if (!parts.length) return null;
  const panel = doc.getElementById('vehicle-inspection');
  const select = doc.getElementById('inspection-link');
  const notice = doc.getElementById('inspection-status');
  const values = doc.getElementById('inspection-values');
  const clearance = doc.getElementById('inspection-clearance');
  const caption = doc.getElementById('inspection-clearance-title');
  const clearanceRows = doc.getElementById('inspection-clearance-rows');
  const linksByVehicle = new Map();
  const fields = Object.fromEntries(['position', 'rotation', 'geometry', 'collider', 'visual']
    .map(key => [key, doc.getElementById('inspection-' + key)]));
  for (const [index, [vehicle, link]] of parts.entries()) {
    if (!linksByVehicle.has(vehicle)) linksByVehicle.set(vehicle, []);
    linksByVehicle.get(vehicle).push(link);
    const option = doc.createElement('option');
    option.value = String(index);
    option.textContent = `${vehicle} · ${link}`;
    select.append(option);
  }
  select.value = '0';
  panel.hidden = false;
  let view, requested;
  function clearClearance() {
    if (clearance.hidden) return;
    clearance.hidden = true;
    caption.textContent = '';
    clearanceRows.replaceChildren();
  }
  function clear(message) {
    if (notice.textContent !== message) notice.textContent = message;
    clearClearance();
    if (values.hidden) return;
    values.hidden = true;
    for (const field of Object.values(fields)) field.textContent = '';
  }
  function invalidate() {
    if (!requested) return;
    requested = undefined;
    wasm.replay_inspect(undefined, 0);
    clear('');
  }
  function choose() {
    if (panel.hidden) return;
    const disabled = !view || view.playing;
    if (select.disabled !== disabled) select.disabled = disabled;
    if (!panel.open || select.disabled) {
      invalidate();
      clear(panel.open ? 'Pause playback to inspect a link.' : '');
      return;
    }
    const index = Number(select.value);
    if (requested?.index === index && requested.tick === view.tick) return;
    requested = { index, tick: view.tick };
    clear(`Reading link at tick ${view.tick}…`);
    wasm.replay_inspect(index, view.tick);
  }
  function showClearance([vehicle, selectedLink], clearances) {
    const links = linksByVehicle.get(vehicle);
    if (!Array.isArray(clearances) || clearances.length !== links.length) {
      clearClearance();
      return;
    }
    const rows = links.map((link, index) => {
      const row = doc.createElement('tr');
      const name = doc.createElement('th');
      const reading = doc.createElement('td');
      if (link === selectedLink) row.setAttribute('aria-current', 'true');
      name.scope = 'row';
      name.textContent = link;
      const gap = clearances[index];
      if (Number.isFinite(gap)) {
        const magnitudeMm = Math.round(Math.abs(gap) * 10000) / 10;
        const sign = gap < 0 ? '−' : gap > 0 ? '+' : '';
        const state = magnitudeMm <= 0.2 ? 'near zero' : gap > 0 ? 'gap' : 'overlap';
        reading.textContent = `${sign}${magnitudeMm.toFixed(1)} mm · ${state}`;
      } else {
        reading.textContent = 'Unresolved';
      }
      row.append(name, reading);
      return row;
    });
    caption.textContent = `Collider clearance · ${vehicle}`;
    clearanceRows.replaceChildren(...rows);
    clearance.hidden = false;
  }
  panel.addEventListener('toggle', choose);
  select.addEventListener('change', choose);
  return {
    invalidate,
    stop() { invalidate(); panel.hidden = true; },
    update(status) {
      if (status) view = status;
      choose();
      if (!requested) return;
      const result = wasm.replay_inspection();
      if (!result) return;
      const { index, tick, sample, colliderGapM, visualGapM, colliderClearancesM } = JSON.parse(result);
      if (index !== requested.index || tick !== requested.tick) return;
      if (!sample) {
        clear(`Link unavailable at tick ${tick}.`);
        return;
      }
      const format = (values, digits) => values.map(value => value.toFixed(digits)).join(', ');
      const height = gap => Number.isFinite(gap) ? `${gap.toFixed(4)} m` : 'Unavailable';
      fields.position.textContent = format(sample.translationM, 4) + ' m';
      fields.rotation.textContent = format(sample.rotationXyzw, 6);
      fields.geometry.textContent = { glb: 'Loaded GLB', collider: 'Collision primitive', absent: 'No visible geometry' }[sample.geometry];
      fields.collider.textContent = height(colliderGapM);
      fields.visual.textContent = height(visualGapM);
      showClearance(parts[index], colliderClearancesM);
      const held = `Held at tick ${tick}`;
      if (notice.textContent !== held) notice.textContent = held;
      values.hidden = false;
    },
  };
}

export function replayPanel(wasm, live = false, observer = false, renderFailed) {
  const message = document.getElementById('load-state');
  const canvas = document.getElementById('view');
  const play = document.getElementById('play');
  const seek = document.getElementById('seek');
  const clock = document.getElementById('tick');
  const observations = document.getElementById('observations');
  const vehicles = document.getElementById('vehicles');
  const appearance = document.getElementById('vehicle-appearance');
  const controls = ['camera', 'camera-help', 'vehicles', 'transport'].map(id => document.getElementById(id));
  const windowNote = document.getElementById('observation-window-note');
  const help = document.getElementById('playback-help');
  let ready = false;
  let stopped = false;
  let liveEnded = false;
  let retainedReport, status;
  const inspection = live ? null : vehicleInspection(wasm, document);
  const control = (action, value = 0) => {
    if (live && (stopped || (action === 'toggle' && (liveEnded || status?.stopped)))) return;
    inspection?.invalidate();
    wasm.replay_control(action, value);
  };
  listen(canvas, wasm, seek, play, control);
  const rows = new Map();
  const outsideWindow = tick => tick < status.firstTick || tick > status.lastTick;
  function syncLiveControls() {
    if (!live || !status) return;
    const ended = liveEnded || status.stopped || stopped;
    play.hidden = ended;
    const guidance = ended
      ? 'Final observation window. Left and right step a tick within it. Home and End jump to either end.'
      : 'Space holds or follows live. Left and right step within the recent observation window.';
    if (guidance !== help.textContent) help.textContent = guidance;
    let hiddenObservation = false;
    for (const { entity, observedTick } of status.vehicles) {
      const jump = rows.get(entity).jump;
      if (!jump) continue;
      const outside = outsideWindow(observedTick);
      const canReplay = outside && retainedReport;
      const label = `${canReplay ? 'Replay ' : ''}${entity} · tick ${observedTick}`;
      if (jump.textContent !== label) jump.textContent = label;
      jump.disabled = !canReplay && (outside || stopped);
      hiddenObservation ||= outside && !canReplay;
    }
    windowNote.hidden = !hiddenObservation;
  }
  const renderUi = () => {
    if (stopped) return;
    const failure = renderFailed ? wasm.replay_render_failure() : null;
    if (failure) return renderFailed(failure);
    const current = wasm.replay_status();
    if (current) {
      status = JSON.parse(current);
      if (!ready) {
        ready = true;
        message.hidden = true;
        for (const element of controls) element.hidden = false;
        for (const [index, vehicle] of status.vehicles.entries()) {
          const row = document.createElement('div');
          const term = document.createElement('dt');
          const value = document.createElement('dd');
          term.textContent = vehicle.entity;
          term.dataset.color = String(index);
          row.append(term, value);
          const action = document.createElement('dd');
          const focus = document.createElement('button');
          focus.type = 'button';
          focus.className = 'vehicle-focus';
          focus.textContent = 'Focus';
          focus.setAttribute('aria-label', `Focus ${vehicle.entity}`);
          focus.setAttribute('aria-pressed', 'false');
          focus.addEventListener('click', () => {
            if (!stopped) wasm.replay_focus_vehicle(vehicle.entity);
          });
          action.append(focus);
          row.append(action);
          vehicles.append(row);
          rows.set(vehicle.entity, { value, focus });
        }
        if (!live && !status.vehicles.some(vehicle => vehicle.observedTick != null)) observations.textContent = 'No observations recorded.';
      }
      seek.min = status.firstTick;
      seek.max = status.lastTick;
      seek.value = status.tick;
      clock.value = `Tick ${status.tick} / ${status.lastTick}`
        + (status.droppedTick == null ? '' : ` · Tick ${status.droppedTick} dropped from the window`);
      play.textContent = live ? (status.stopped ? 'Stopped' : status.playing ? 'Hold' : 'Follow live') : (status.playing ? 'Pause' : 'Play');
      play.disabled = status.firstTick === status.lastTick || live && status.stopped;
      const visualMessage = status.visuals?.unavailable > 0
        ? 'Some vehicle visuals are unavailable. Showing collision shapes.'
        : status.visuals?.pending > 0 ? 'Loading vehicle visuals…' : '';
      if (appearance.textContent !== visualMessage) appearance.textContent = visualMessage;
      appearance.hidden = !visualMessage;
      for (const vehicle of status.vehicles) {
        const row = rows.get(vehicle.entity);
        if (!row.jump && vehicle.observedTick != null) {
          row.jump = document.createElement('button');
          row.jump.type = 'button';
          row.jump.textContent = `${vehicle.entity} · tick ${vehicle.observedTick}`;
          row.jump.addEventListener('click', () => {
            if (stopped) return;
            if (!live) {
              control('seek', vehicle.observedTick);
            } else if (outsideWindow(vehicle.observedTick)) {
              if (retainedReport) location.assign(retainedReplayUrl(retainedReport, vehicle.observedTick));
            } else {
              control('seek-exact', vehicle.observedTick);
            }
          });
          observations.append(row.jump);
        }
        const { value, jump, focus } = row;
        const delivered = vehicle.observedTick != null && vehicle.observedTick <= status.tick;
        value.textContent = delivered ? `${status.meaning?.label||"Observation"} at ${vehicle.observedTick}`
          : status.stopped && status.tick === status.lastTick ? 'No observation' : 'En route';
        if (jump) jump.setAttribute('aria-current', String(vehicle.observedTick === status.tick));
        const pressed = String(status.focusedVehicle === vehicle.entity);
        if (focus.getAttribute('aria-pressed') !== pressed) focus.setAttribute('aria-pressed', pressed);
      }
      syncLiveControls();
      inspection?.update(status);
    } else {
      inspection?.update();
    }
    window.requestAnimationFrame(renderUi);
  };
  window.requestAnimationFrame(renderUi);
  return {
    ready: () => ready,
    finishLive(report) {
      if (stopped) return;
      liveEnded = true;
      retainedReport = report;
      syncLiveControls();
    },
    stop() {
      stopped = true;
      retainedReport = undefined;
      syncLiveControls();
      inspection?.stop();
      for (const { focus } of rows.values()) {
        focus.disabled = true;
        focus.setAttribute('aria-pressed', 'false');
      }
    },
  };
}

const replayLoadMessages = {
  inputs: 'Reading the authorized recording and loading the Bevy viewer…',
  recording: 'Reading the authorized recording…',
  bundle: 'Loading the Bevy WebAssembly viewer…',
};

class ReplayOpenFailure extends Error {
  constructor(stage) {
    super('Replay startup failed');
    this.stage = stage;
  }
}

export async function prepareReplay(loadRecording, loadBundle, notice) {
  notice(replayLoadMessages.inputs);
  let pending = 2;
  const load = async (source, failure, remaining) => {
    try {
      const result = await source();
      if (--pending === 1) notice(replayLoadMessages[remaining]);
      return result;
    } catch (error) {
      pending = 0;
      throw error instanceof ReplayOpenFailure ? error : new ReplayOpenFailure(failure);
    }
  };
  return Promise.all([load(loadRecording, 'recording', 'bundle'), load(loadBundle, 'bundle', 'recording')]);
}

// Animation-frame delivery can pause in a hidden tab. A slow notice never ends this wait.
export function waitForReplayFrame(frameReady, onReady, onFailure, schedule) {
  let cancelled = false;
  const poll = () => {
    if (cancelled) return;
    try {
      if (frameReady()) onReady();
      else schedule(poll);
    } catch (error) { onFailure(error); }
  };
  schedule(poll);
  return () => { cancelled = true; };
}

async function openReplay() {
  const message = document.getElementById('load-state');
  const reload = document.getElementById('reload-replay');
  if (!navigator.gpu) {
    message.textContent = '3D replay requires WebGPU.';
    return;
  }
  reload.onclick = () => window.location.reload();
  window.addEventListener('pageshow', event => { if (event.persisted) window.location.reload(); });
  let failure = 'recording';
  try {
    const { recording, tick } = recordingRequest(window.location.href);
    const [bytes, wasm] = await prepareReplay(async () => {
      const response = await fetch(recording, {
        credentials: 'same-origin', cache: 'no-store', redirect: 'manual', signal: AbortSignal.timeout(30_000),
      });
      if (!response.ok) throw new ReplayOpenFailure(liveAdmissionRefused(response) ? 'denied' : 'recording');
      return new Uint8Array(await response.arrayBuffer());
    }, viewer, text => { message.textContent = text; });
    failure = 'renderer';
    let slow = false;
    let panel;
    const startupNotice = () => {
      message.textContent = document.hidden ? 'Return to this tab to see the Bevy view when it is ready.'
        : slow ? 'Bevy WebGPU is still preparing its first frame…' : 'Starting Bevy WebGPU…';
    };
    startupNotice();
    wasm.start_replay(bytes, tick);
    const stop = waitForReplayFrame(() => {
      const failed = wasm.replay_render_failure();
      if (failed) throw new ReplayOpenFailure(failed);
      return wasm.replay_frame_ready();
    }, () => {
      finishLoading();
      reload.hidden = true;
      panel = replayPanel(wasm, false, false, fail);
    }, error => fail(error instanceof ReplayOpenFailure ? error.stage : 'renderer'),
    callback => window.requestAnimationFrame(callback));
    const timer = window.setTimeout(() => {
      slow = true;
      reload.hidden = false;
      startupNotice();
    }, 15_000);
    const runtimeError = event => {
      if (!((event.error ?? event.reason) instanceof WebAssembly.RuntimeError)) return;
      fail('renderer');
    };
    const finishLoading = () => {
      stop();
      window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', startupNotice);
    };
    const cleanup = () => {
      finishLoading();
      panel?.stop();
      window.removeEventListener('error', runtimeError);
      window.removeEventListener('unhandledrejection', runtimeError);
      window.removeEventListener('pagehide', cleanup);
    };
    const fail = stage => {
      cleanup();
      for (const id of ['camera', 'camera-help', 'vehicles', 'transport', 'view']) document.getElementById(id).hidden = true;
      replayFailure(message, reload, stage);
    };
    document.addEventListener('visibilitychange', startupNotice);
    window.addEventListener('error', runtimeError);
    window.addEventListener('unhandledrejection', runtimeError);
    window.addEventListener('pagehide', cleanup);
  } catch (error) {
    replayFailure(message, reload, error instanceof ReplayOpenFailure ? error.stage : failure);
  }
}

function replayFailure(message, reload, stage) {
  message.hidden = false;
  message.textContent = {
    denied: 'This recording or tick is unavailable to the current caller.',
    recording: 'The recording could not be read.',
    bundle: 'The Bevy WebAssembly viewer could not load.',
    pipeline: 'Bevy WebGPU could not prepare the replay scene.',
    'device-lost': 'The WebGPU device was disconnected or reset.',
    'out-of-memory': 'WebGPU ran out of memory while rendering this recording.',
    validation: 'WebGPU refused a rendering operation for this recording.',
  }[stage] ?? 'Bevy WebGPU could not render this recording.';
  reload.hidden = false;
}

const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const delay = ms => new Promise(resolve => window.setTimeout(resolve, ms));

export function liveRequest(page) {
  const url = new URL(page);
  const run = url.pathname.match(/^\/live\/([^/]+)\/3d$/)?.[1];
  if (!uuid.test(run ?? '') || url.search || url.hash) throw new Error('Invalid live view address.');
  return { run, observations: new URL(url.pathname + '/observations', url.origin) };
}

export function liveAdmissionRefused(response) {
  return response.type === 'opaqueredirect' || response.status >= 300 && response.status < 400
    || [401, 403, 404].includes(response.status);
}

function observerReport(link) {
  const match = /^<\/review\/([a-f0-9-]{36})\/3d>; rel=related; type="text\/html"$/.exec(link);
  return match?.[0] === link && uuid.test(match[1]) ? match[1] : undefined;
}

export async function openObserver(loadViewer = viewer) {
  const message = document.getElementById('load-state');
  const status = document.getElementById('observer-status');
  const canvas = document.getElementById('view');
  const task = document.getElementById('observer-task');
  const replay = document.getElementById('observer-replay-3d');
  const report = document.getElementById('observer-report');
  document.getElementById('observer').hidden = false;
  document.getElementById('replay-title').textContent = 'Watch live in 3D';
  message.textContent = 'Waiting for live observations…';
  if (!navigator.gpu) {
    message.textContent = 'Live 3D requires WebGPU.';
    return;
  }
  const lifetime = new AbortController();
  window.addEventListener('pagehide', () => lifetime.abort(), { once: true });
  window.addEventListener('pageshow', event => { if (event.persisted) location.reload(); });
  let panel;
  let wasm;
  let sampled = false;
  const refused = () => {
    wasm?.observer_refuse();
    panel?.stop();
    for (const link of [replay, report]) {
      link.hidden = true;
      link.removeAttribute('href');
    }
    for (const id of ['view', 'camera', 'camera-help', 'vehicles', 'vehicle-appearance', 'transport']) {
      document.getElementById(id).hidden = true;
    }
    document.getElementById('vehicles').replaceChildren();
    document.getElementById('observations').replaceChildren();
    document.getElementById('tick').value = '';
    status.textContent = '';
    message.hidden = false;
    message.textContent = 'These live observations are unavailable to the current caller.';
  };
  try {
    const { run, observations } = liveRequest(location.href);
    canvas.setAttribute('aria-label', 'Live 3D simulation');
    wasm = await loadViewer();
    if (lifetime.signal.aborted) return;
    wasm.start_observer(run);
    panel = replayPanel(wasm, true, true);
    while (!lifetime.signal.aborted) {
      let input, response;
      try {
        response = await fetch(observations, {
          credentials: 'same-origin', cache: 'no-store', redirect: 'manual',
          signal: AbortSignal.any([lifetime.signal, AbortSignal.timeout(65_000)]),
        });
        if (lifetime.signal.aborted) return;
        if (liveAdmissionRefused(response)) return refused();
        if (!response.ok) throw new Error('Live observation interrupted');
        input = await response.text();
      } catch {
        if (lifetime.signal.aborted) return;
        status.textContent = 'Disconnected. Rejoining this run…';
        await delay(1_000);
        continue;
      }
      if (lifetime.signal.aborted) return;
      const state = wasm.observer_update(input);
      if (state === 'retained' || state === 'stopped') {
        const admitted = state === 'retained' ? observerReport(response.headers.get('link')) : undefined;
        panel.finishLive(admitted);
        task.textContent = 'Open Task';
        if (admitted) {
          replay.href = retainedReplayUrl(admitted, 0);
          replay.hidden = false;
          const timeline = new URL(task.href);
          timeline.search = new URLSearchParams({view: 'runs', report: admitted});
          report.href = timeline.href;
          report.hidden = false;
        }
        status.textContent = state === 'retained'
          ? 'This run stopped. Showing recorded observations.'
          : 'This run stopped. Open its Task to check for a report.';
        if (!sampled && state === 'stopped') message.textContent = 'No final observation window is available.';
        else if (!panel.ready()) message.textContent = 'Starting the Bevy WebGPU viewer…';
        return;
      }
      sampled ||= state === 'advancing';
      status.textContent = state === 'advancing' ? 'Live observations · read only'
        : panel.ready() ? 'Waiting for another observation…' : 'Waiting for the run to begin…';
      await delay(250);
    }
  } catch {
    if (lifetime.signal.aborted) return;
    if (panel) return refused();
    message.textContent = 'The Bevy WebGPU live viewer could not start.';
  }
}

const failurePhases = {
  attach: 'Browser attachment',
  device: 'WebGPU device handshake',
  world: 'World initialization',
  initialMeasurement: 'Initial physics measurement',
  stepMeasurement: 'Physics step',
};
const failureCodes = {
  timeout: 'timed out',
  disconnected: 'lost its connection',
  deviceUnavailable: 'requires a compatible WebGPU device',
  deviceLost: 'lost the WebGPU device',
  rejectedMessage: 'received an invalid execution message',
  rejectedMeasurement: 'rejected the measured poses',
  executionFailed: 'could not finish in this browser',
  stopped: 'stopped before receiving the sample',
};

export function browserFailureText(failure) {
  if (!failure || !Object.hasOwn(failurePhases, failure.phase) || !Object.hasOwn(failureCodes, failure.code)) return null;
  if (failure.phase === 'device' && failure.code === 'deviceUnavailable') {
    return 'This browser can’t run the simulation with WebGPU. Choose “On the server in background” when starting a new run.';
  }
  if (failure.phase === 'device' && failure.code === 'timeout') {
    return 'Browser startup timed out while preparing WebAssembly or WebGPU.';
  }
  const tick = Number.isInteger(failure.expectedTick) && failure.expectedTick >= 0 && failure.expectedTick <= 4294967295
    ? ` at tick ${failure.expectedTick}` : '';
  return `${failurePhases[failure.phase]}${tick} ${failureCodes[failure.code]}.`;
}

// Keep in sync with the server's BROWSER_STEP_WINDOW.
const executorStepWindow = 12;
const deviceStartupMs = 55_000;

function untilAbort(promise, signal) {
  return new Promise((resolve, reject) => {
    const abort = () => reject(signal.reason);
    signal.addEventListener('abort', abort, { once: true });
    Promise.resolve(promise).then(value => {
      signal.removeEventListener('abort', abort);
      resolve(value);
    }, error => {
      signal.removeEventListener('abort', abort);
      reject(error);
    });
    if (signal.aborted) abort();
  });
}

export async function openExecution(run, loadViewer = viewer) {
  const message = document.getElementById('load-state');
  const state = document.getElementById('execution-status');
  const keepOpen = document.getElementById('execution-keep-open');
  const report = document.getElementById('execution-report');
  const task = document.getElementById('execution-task');
  const replay3d = document.getElementById('execution-replay-3d');
  const replayEarth = document.getElementById('execution-replay-earth');
  const scene = document.querySelector('.scene');
  document.getElementById('execution').hidden = false;
  document.getElementById('replay-title').textContent = 'Browser simulation';
  message.hidden = true;
  scene.hidden = true;
  const path = '/execute/' + run;
  const lifetime = new AbortController();
  let socket, panel, wasm, device, deviceProblem;
  let handshakeSent = false, active = false, processing = false, advancing = false, retaining = false;
  let failed = false, leaving = false, terminal = false;
  let retentionControls, latestStep = 0;
  let preparingApp = false;
  let statusRead = 0;
  const queue = [];
  const statusError = 'The browser Task could not be checked. Open the Task to check access.';
  const attachError = 'This page could not attach to the browser Task. Open the Task for its outcome.';
  const readStatus = async () => {
    const read = ++statusRead;
    const response = await fetch(path + '/status', {
      credentials: 'same-origin', cache: 'no-store', redirect: 'error',
      signal: AbortSignal.any([lifetime.signal, AbortSignal.timeout(10_000)]),
    });
    if (!response.ok) throw new Error('The browser Task is unavailable.');
    const value = await response.json();
    if (value.run !== run || value.execution !== 'browser' || typeof value.terminal !== 'boolean' ||
        ![null, 'waiting', 'claimed'].includes(value.attachment)) throw new Error('The browser Task changed.');
    if (read !== statusRead || leaving) return value;
    if (/^[a-f0-9]{64}$/.test(value.compatibilityId ?? '')) {
      document.getElementById('execution-compatibility').textContent = 'Device compatibility ' + value.compatibilityId;
    }
    if (value.terminal) {
      terminal = true;
      queue.length = 0;
      if (!active) scene.hidden = true;
      keepOpen.hidden = true;
      task.textContent = 'Open Task';
      const incompatible = value.state === 'failed' && value.forkFailure === 'incompatibleContinuation';
      const diagnostic = incompatible ? 'This fork needs the parent run’s simulator build and GPU profile.'
        : browserFailureText(value.browserFailure);
      const outcome = value.state === 'succeeded' ? 'Simulation complete.'
        : value.state === 'failed' ? 'Simulation failed.' : 'Simulation stopped.';
      const hasReport = typeof value.retainedReport === 'string' && uuid.test(value.retainedReport);
      const hasRecording = hasReport && typeof value.poseRecording === 'string' && uuid.test(value.poseRecording);
      if (hasReport) {
        const link = new URL(report.dataset.app);
        link.searchParams.set('view', 'runs');
        link.searchParams.set('report', value.retainedReport);
        report.href = link.href;
        report.hidden = false;
        state.textContent = incompatible ? diagnostic + ' Open the retained report for details.'
          : diagnostic ?? `${outcome} Report retained.`;
      } else state.textContent = diagnostic ?? `${outcome} No readable retained report is available.`;
      if (hasRecording) {
        replay3d.href = retainedReplayUrl(value.retainedReport, 0);
        replay3d.hidden = false;
        if (value.recordingGeographic === true) {
          const url = new URL('/apps/earth/globe', report.dataset.app);
          url.search = new URLSearchParams({recording: value.poseRecording, tick: '0'});
          replayEarth.href = url.href;
          replayEarth.hidden = false;
        }
      }
      panel?.finishLive(hasRecording ? value.retainedReport : undefined);
    }
    return value;
  };
  const discardStartup = () => {
    if (!preparingApp) return;
    preparingApp = false;
    // A trapped Wasm instance must not obstruct the browser's own cleanup.
    try { wasm.executor_cancel_startup(); } catch {}
  };
  const stopUnattachedScene = () => {
    discardStartup();
    keepOpen.hidden = true;
    scene.hidden = true;
    panel?.stop();
  };
  const stopIfUnavailable = status => {
    if (status.terminal) {
      stopUnattachedScene();
      return true;
    }
    if (status.attachment !== 'claimed') return false;
    state.textContent = 'Another tab has already started this run.';
    stopUnattachedScene();
    return true;
  };
  window.addEventListener('pagehide', () => {
    leaving = true;
    lifetime.abort();
    queue.length = 0;
    try {
      if (!terminal) stopUnattachedScene();
    } finally {
      socket?.close();
    }
  }, { once: true });
  const observeFinish = async () => {
    const until = performance.now() + 160_000;
    while (!leaving && performance.now() < until) {
      if ((await readStatus()).terminal || leaving) return;
      await delay(750);
    }
    if (!failed && !leaving) state.textContent = 'Report publication is pending. Open the Task to see its current status.';
  };

  let startupError = statusError;
  const finish = () => void observeFinish().catch(() => {
    if (!failed && !terminal && !leaving) state.textContent = 'Open the Task to check its outcome.';
  });
  const fail = (text, signal, failedRetention = false) => {
    if (failed || (retaining && !failedRetention) || leaving || terminal) return;
    failed = true;
    queue.length = 0;
    if (!active) scene.hidden = true;
    keepOpen.hidden = true;
    task.textContent = 'Open Task';
    state.textContent = text;
    discardStartup();
    panel?.stop();
    if (signal && socket?.readyState === WebSocket.OPEN) {
      socket.send(JSON.stringify({[signal]: {}}));
    }
    socket?.close();
    if (socket && !retaining) finish();
  };
  const deviceFailure = (text, signal = 'deviceUnavailable') => {
    deviceProblem = { text, signal };
    state.textContent = text;
    stopUnattachedScene();
  };

  try {
    state.textContent = 'Checking the browser Task…';
    let status = await readStatus();
    if (leaving || stopIfUnavailable(status)) return;
    if (status.attachment === null) {
      state.textContent = 'Waiting for Sim to prepare the browser Task…';
      const attachDeadline = performance.now() + 30_000;
      while (status.attachment === null && performance.now() < attachDeadline) {
        await delay(250);
        if (leaving) return;
        if (performance.now() >= attachDeadline) break;
        status = await readStatus();
        if (leaving || stopIfUnavailable(status)) return;
      }
      if (status.attachment !== 'waiting') {
        fail(attachError);
        return;
      }
    }
    if (!navigator.gpu) {
      deviceFailure('Running in this browser requires WebGPU.');
    } else {
      const startup = new AbortController();
      const signal = AbortSignal.any([lifetime.signal, startup.signal]);
      const deviceDeadline = performance.now() + deviceStartupMs;
      const timer = window.setTimeout(() => startup.abort(), deviceStartupMs);
      const expired = () => startup.signal.aborted || performance.now() >= deviceDeadline;
      let timeoutText = 'Loading the simulation WebAssembly timed out. Open the Task for its outcome.';
      const timedOut = () => {
        startup.abort();
        deviceFailure(timeoutText, 'deviceTimeout');
      };
      keepOpen.hidden = false;
      state.textContent = 'Loading the simulation WebAssembly…';
      startupError = 'The simulation WebAssembly could not load. Open the Task for its outcome.';
      try {
        wasm = await untilAbort(loadViewer(signal), signal);
        if (leaving) return;
        if (!expired()) {
          state.textContent = 'Starting the Bevy WebGPU device…';
          startupError = 'Bevy could not start a compatible WebGPU device. Open the Task for its outcome.';
          timeoutText = 'Starting the Bevy WebGPU device timed out. Open the Task for its outcome.';
          scene.hidden = false;
          preparingApp = true;
          wasm.start_executor();
          panel = replayPanel(wasm, true, false, code => {
            if (code === 'device-lost' && !handshakeSent) {
              deviceFailure('The browser lost its WebGPU device before it could start.');
            } else {
              const lost = code === 'device-lost';
              fail(lost ? 'The browser lost its WebGPU device. Open the Task for its outcome.'
                : 'Bevy could not continue rendering. Open the Task for its outcome.', lost ? 'deviceLost' : 'executionFailed');
            }
          });
          while (!failed && !leaving && !deviceProblem && !device && !expired()) {
            try {
              device = wasm.executor_device();
              if (device) preparingApp = false;
            } catch {
              if (!expired()) deviceFailure(startupError);
            }
            if (!device && !deviceProblem && !expired()) await untilAbort(delay(100), signal);
          }
        }
        if (failed || leaving) return;
        if (!deviceProblem && expired()) timedOut();
      } catch (error) {
        if (failed || leaving) return;
        if (!expired()) throw error;
        if (!deviceProblem) timedOut();
      } finally {
        window.clearTimeout(timer);
      }
    }
    startupError = statusError;
    status = await readStatus();
    if (failed || leaving || stopIfUnavailable(status)) return;
    if (status.attachment !== 'waiting') {
      stopUnattachedScene();
      fail(attachError);
      return;
    }
    startupError = attachError;
    const endpoint = new URL(path + '/socket', location.origin);
    endpoint.protocol = endpoint.protocol === 'https:' ? 'wss:' : 'ws:';
    if (!deviceProblem) state.textContent = 'Connecting to the browser Task…';
    socket = new WebSocket(endpoint);
    socket.onopen = () => {
      if (handshakeSent || failed || leaving || terminal) return;
      if (deviceProblem) {
        fail(deviceProblem.text, deviceProblem.signal);
        return;
      }
      socket.send(JSON.stringify({device: {profile: device}}));
      handshakeSent = true;
      state.textContent = 'Connected. Waiting for Sim to admit the world…';
    };
    const canMeasure = () => !failed && !leaving && !terminal && !retaining &&
      socket.readyState === WebSocket.OPEN;
    const invalidMessage = (failedRetention = false) => fail(active
      ? 'The browser could not complete this physics step. Open the Task for its outcome.'
      : 'The browser could not construct the admitted world. Open the Task for its outcome.', 'executionFailed', failedRetention);
    const drain = async () => {
      if (processing) return;
      processing = true;
      try {
        while (queue.length && canMeasure()) {
          const next = queue.shift();
          if (next.type === 'open') {
            state.textContent = 'Constructing the admitted vehicle world…';
            const measurement = await wasm.executor_open(run, JSON.stringify({vehicles: next.vehicles, ground: next.ground}));
            if (!canMeasure()) continue;
            active = true;
            state.textContent = 'Waiting for Sim to accept the first physics measurement…';
            socket.send(measurement);
            void readStatus().catch(() => {});
          } else {
            const measurement = await wasm.executor_step(next.tick, JSON.stringify(next.controls));
            if (!canMeasure()) continue;
            socket.send(measurement);
            if (!advancing) {
              state.textContent = 'Advancing on this browser’s device.';
              advancing = true;
            }
          }
        }
      } catch {
        invalidMessage();
      } finally {
        processing = false;
        if (retentionControls !== undefined && !leaving) {
          const controls = retentionControls;
          retentionControls = undefined;
          try { wasm.executor_finish(JSON.stringify(controls)); }
          catch { invalidMessage(true); }
        }
      }
    };
    socket.onmessage = event => {
      if (deviceProblem || !canMeasure()) return;
      try {
        // The admitted world has its own Wasm byte limit. Only that message may
        // be large. Bound post-open messages before parsing or queuing them.
        if (!handshakeSent || typeof event.data !== 'string' || (active && event.data.length > 8192)) throw new Error();
        const next = JSON.parse(event.data);
        if (next.type === 'open' && !active && !processing && next.run === run &&
            Array.isArray(next.vehicles)) {
          queue.push(next);
        } else if (next.type === 'step' && active && Array.isArray(next.controls) &&
            next.tick === latestStep + 1 && next.tick <= 0xffff_ffff &&
            queue.length + Number(processing) < executorStepWindow) {
          latestStep = next.tick;
          queue.push(next);
        } else if (next.type === 'retaining' && active && Array.isArray(next.controls)) {
          queue.length = 0;
          retentionControls = next.controls;
          retaining = true;
          keepOpen.hidden = true;
          task.textContent = 'Open Task';
          panel?.finishLive();
          state.textContent = 'Physics finished. Retaining the report…';
          finish();
        } else throw new Error();
        return drain();
      } catch { invalidMessage(); }
    };
    socket.onclose = async () => {
      queue.length = 0;
      if (failed || leaving || retaining || terminal) return;
      if (!handshakeSent) {
        stopUnattachedScene();
        try {
          const status = await readStatus();
          if (!leaving && !stopIfUnavailable(status)) state.textContent = attachError;
        } catch {
          if (!leaving) state.textContent = statusError;
        }
        return;
      }
      fail(active ? 'The browser execution connection closed. Open the Task to check its outcome.'
        : 'The connection closed before the first measurement. Open the Task to check its outcome.');
    };
  } catch {
    if (leaving) return;
    stopUnattachedScene();
    fail(startupError);
  }
}

if (typeof document !== 'undefined') {
  const run = location.pathname.match(/^\/execute\/([^/]+)$/)?.[1];
  if (uuid.test(run ?? '')) void openExecution(run);
  else if (location.pathname.startsWith('/live/')) void openObserver();
  else void openReplay();
}
