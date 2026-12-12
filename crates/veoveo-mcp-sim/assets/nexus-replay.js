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

function listen(canvas, wasm, seek, play) {
  const control = (action, value = 0) => wasm.replay_control(action, value);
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
    ['PageDown', 'next-second'], ['d', 'next-delivery'],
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

async function viewer() {
  const wasm = await import('./nexus_replay.js');
  await wasm.default({ module_or_path: new URL('./nexus_replay_bg.wasm', import.meta.url) });
  return wasm;
}

function replayPanel(wasm, live = false, observer = false, renderFailed) {
  const message = document.getElementById('load-state');
  const canvas = document.getElementById('view');
  const play = document.getElementById('play');
  const seek = document.getElementById('seek');
  const clock = document.getElementById('tick');
  const deliveries = document.getElementById('deliveries');
  const vehicles = document.getElementById('vehicles');
  const appearance = document.getElementById('vehicle-appearance');
  const controls = ['camera', 'camera-help', 'vehicles', 'transport'].map(id => document.getElementById(id));
  let ready = false;
  let stopped = false;
  listen(canvas, wasm, seek, play);
  const rows = new Map();
  const renderUi = () => {
    if (stopped) return;
    const failure = renderFailed ? wasm.replay_render_failure() : null;
    if (failure) return renderFailed(failure);
    const current = wasm.replay_status();
    if (current) {
      const status = JSON.parse(current);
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
          vehicles.append(row);
          rows.set(vehicle.entity, { value });
        }
        if (!live && !status.vehicles.some(vehicle => vehicle.deliveryTick != null)) deliveries.textContent = 'No deliveries recorded.';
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
        if (!row.jump && vehicle.deliveryTick != null) {
          row.jump = document.createElement('button');
          row.jump.type = 'button';
          row.jump.textContent = `${vehicle.entity} · tick ${vehicle.deliveryTick}`;
          row.jump.addEventListener('click', () => wasm.replay_control('seek', vehicle.deliveryTick));
          deliveries.append(row.jump);
        }
        const { value, jump } = row;
        const delivered = vehicle.deliveryTick != null && vehicle.deliveryTick <= status.tick;
        value.textContent = delivered ? `Delivered at ${vehicle.deliveryTick}`
          : status.stopped && status.tick === status.lastTick ? (observer ? 'No delivery observed' : 'No delivery') : 'En route';
        if (jump) jump.setAttribute('aria-current', String(vehicle.deliveryTick === status.tick));
      }
    }
    window.requestAnimationFrame(renderUi);
  };
  window.requestAnimationFrame(renderUi);
  return { ready: () => ready, stop: () => { stopped = true; } };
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

async function openObserver() {
  const message = document.getElementById('load-state');
  const status = document.getElementById('observer-status');
  const canvas = document.getElementById('view');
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
  const refused = () => {
    wasm?.observer_refuse();
    panel?.stop();
    for (const id of ['view', 'camera', 'camera-help', 'vehicles', 'transport']) {
      document.getElementById(id).hidden = true;
    }
    document.getElementById('vehicles').replaceChildren();
    document.getElementById('deliveries').replaceChildren();
    document.getElementById('tick').value = '';
    status.textContent = '';
    message.hidden = false;
    message.textContent = 'These live observations are unavailable to the current caller.';
  };
  try {
    const { run, observations } = liveRequest(location.href);
    canvas.setAttribute('aria-label', 'Live 3D simulation');
    wasm = await viewer();
    if (lifetime.signal.aborted) return;
    wasm.start_observer(run);
    panel = replayPanel(wasm, true, true);
    while (!lifetime.signal.aborted) {
      let input;
      try {
        const response = await fetch(observations, {
          credentials: 'same-origin', cache: 'no-store', redirect: 'manual',
          signal: AbortSignal.any([lifetime.signal, AbortSignal.timeout(5_000)]),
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
      const value = JSON.parse(input);
      wasm.observer_update(input);
      if (value.state === 'stopped') {
        status.textContent = 'This run stopped. Open its Task to see the retained report.';
        message.hidden = true;
        return;
      }
      status.textContent = value.state === 'advancing' ? 'Live observations · read only'
        : panel.ready() ? 'Waiting for another observation…' : 'Waiting for the run to begin…';
      await delay(250);
    }
  } catch {
    if (lifetime.signal.aborted) return;
    if (panel) return refused();
    message.textContent = 'The Bevy WebGPU live viewer could not start.';
  }
}

async function openExecution(run) {
  const message = document.getElementById('load-state');
  const state = document.getElementById('execution-status');
  const report = document.getElementById('execution-report');
  document.getElementById('execution').hidden = false;
  document.getElementById('replay-title').textContent = 'Browser simulation';
  message.textContent = 'Preparing the browser WebGPU device…';
  const path = '/execute/' + run;
  const readStatus = async () => {
    const response = await fetch(path + '/status', {
      credentials: 'same-origin', cache: 'no-store', redirect: 'error', signal: AbortSignal.timeout(10_000),
    });
    if (!response.ok) throw new Error('The browser Task is unavailable.');
    const value = await response.json();
    if (value.run !== run || value.execution !== 'browser') throw new Error('The browser Task changed.');
    if (/^[a-f0-9]{64}$/.test(value.compatibilityId ?? '')) {
      document.getElementById('execution-compatibility').textContent = 'Device compatibility ' + value.compatibilityId;
    }
    if (value.terminal) {
      if (uuid.test(value.retainedReport ?? '')) {
        const link = new URL(report.dataset.app);
        link.searchParams.set('view', 'runs');
        link.searchParams.set('report', value.retainedReport);
        report.href = link.href;
        report.hidden = false;
        state.textContent = value.state === 'succeeded' ? 'Simulation complete. Report retained.' : 'Simulation stopped. Report retained.';
      } else state.textContent = 'The simulation stopped. No readable retained report is available.';
    }
    return value;
  };
  const observeFinish = async () => {
    const until = performance.now() + 160_000;
    do {
      if ((await readStatus()).terminal) return;
      await delay(750);
    } while (performance.now() < until);
    state.textContent = 'Report publication is pending. Open the Task to see its current status.';
  };

  let socket;
  let panel;
  try {
    if ((await readStatus()).terminal) { message.hidden = true; return; }
    if (!navigator.gpu) {
      message.textContent = 'Running in this browser requires WebGPU.';
      return;
    }
    const deviceDeadline = performance.now() + 55_000;
    const wasm = await viewer();
    wasm.start_executor();
    panel = replayPanel(wasm, true);
    let device;
    while (!device && performance.now() < deviceDeadline) {
      device = wasm.executor_device();
      if (!device) await delay(100);
    }
    if (!device) throw new Error('This browser does not have a compatible WebGPU device.');
    let waiting;
    const attachDeadline = performance.now() + 30_000;
    while (!waiting && performance.now() < attachDeadline) {
      const status = await readStatus();
      if (status.terminal) { message.hidden = true; return; }
      waiting = status.waiting;
      if (!waiting) await delay(250);
    }
    if (!waiting) throw new Error('This Task is no longer waiting for a browser.');
    const endpoint = new URL(path + '/socket', location.origin);
    endpoint.protocol = endpoint.protocol === 'https:' ? 'wss:' : 'ws:';
    socket = new WebSocket(endpoint);
    let active = false, processing = false, retaining = false, failed = false;
    socket.onopen = () => {
      socket.send(JSON.stringify({ type: 'device', profile: device }));
      message.textContent = 'Preparing the admitted vehicle world…';
    };
    socket.onmessage = async event => {
      try {
        if (processing) throw new Error('Overlapping physics steps.');
        processing = true;
        const next = JSON.parse(event.data);
        let sample;
        if (next.type === 'open' && !active && next.run === run) {
          sample = await wasm.executor_open(run, JSON.stringify(next.vehicles));
          active = true;
          state.textContent = 'Advancing on this browser’s device.';
        } else if (next.type === 'step' && active && !retaining && Number.isSafeInteger(next.tick)) {
          sample = await wasm.executor_step(next.tick, JSON.stringify(next.controls));
        } else if (next.type === 'retaining' && active && !retaining) {
          retaining = true;
          wasm.executor_finish(JSON.stringify(next.controls));
          state.textContent = 'Physics finished. Retaining the report…';
          void observeFinish().catch(() => { state.textContent = 'Open the Task to check report access.'; });
        } else throw new Error('Unexpected browser execution message.');
        if (sample && socket.readyState === WebSocket.OPEN) socket.send('{"type":"measure","sample":' + sample + '}');
        if (next.type === 'open') void readStatus().catch(() => {});
      } catch {
        failed = true;
        if (socket.readyState === WebSocket.OPEN) socket.send('{"type":"deviceUnavailable"}');
        socket.close();
        panel.stop();
        message.hidden = false;
        message.textContent = 'Browser execution stopped. Open the Task for its outcome.';
      } finally { processing = false; }
    };
    socket.onclose = () => {
      if (retaining) return;
      if (!failed) {
        panel.stop();
        message.hidden = false;
        message.textContent = 'The browser execution connection has closed.';
      }
      void observeFinish().catch(() => { state.textContent = 'Open the Task to check its outcome.'; });
    };
    window.addEventListener('pagehide', () => socket.close(), { once: true });
  } catch {
    socket?.close();
    panel?.stop();
    message.textContent = 'Could not prepare browser execution. Open the Task for its outcome.';
  }
}

if (typeof document !== 'undefined') {
  const run = location.pathname.match(/^\/execute\/([^/]+)$/)?.[1];
  if (uuid.test(run ?? '')) void openExecution(run);
  else if (location.pathname.startsWith('/live/')) void openObserver();
  else void openReplay();
}
