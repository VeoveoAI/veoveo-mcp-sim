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

async function openReplay() {
  const message = document.getElementById('load-state');
  if (!navigator.gpu) {
    message.textContent = '3D replay requires WebGPU.';
    return;
  }
  const canvas = document.getElementById('view');
  const play = document.getElementById('play');
  const seek = document.getElementById('seek');
  const clock = document.getElementById('tick');
  const deliveries = document.getElementById('deliveries');
  const vehicles = document.getElementById('vehicles');
  const controls = ['camera', 'camera-help', 'vehicles', 'transport'].map(id => document.getElementById(id));
  let ready = false;
  let expired = false;
  const timer = window.setTimeout(() => {
    expired = true;
    message.textContent = 'The Bevy WebGPU viewer could not start.';
  }, 45_000);

  try {
    const { recording, tick } = recordingRequest(window.location.href);
    const response = await fetch(recording, {
      credentials: 'same-origin', cache: 'no-store', redirect: 'error', signal: AbortSignal.timeout(30_000),
    });
    if (!response.ok) {
      window.clearTimeout(timer);
      message.textContent = 'This recording or tick is unavailable to the current caller.';
      return;
    }
    const bytes = new Uint8Array(await response.arrayBuffer());
    const wasm = await import('./nexus_replay.js');
    await wasm.default({ module_or_path: new URL('./nexus_replay_bg.wasm', import.meta.url) });
    if (expired) return;
    listen(canvas, wasm, seek, play);
    wasm.start_replay(bytes, tick);
    const rows = new Map();
    const renderUi = () => {
      if (expired) return;
      const current = wasm.replay_status();
      if (current) {
        const status = JSON.parse(current);
        if (!ready) {
          ready = true;
          window.clearTimeout(timer);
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
            let jump;
            if (vehicle.deliveryTick != null) {
              jump = document.createElement('button');
              jump.type = 'button';
              jump.textContent = `${vehicle.entity} · tick ${vehicle.deliveryTick}`;
              jump.addEventListener('click', () => wasm.replay_control('seek', vehicle.deliveryTick));
              deliveries.append(jump);
            }
            rows.set(vehicle.entity, { value, jump });
          }
          if (!deliveries.children.length) deliveries.textContent = 'No deliveries recorded.';
        }
        seek.min = status.firstTick;
        seek.max = status.lastTick;
        seek.value = status.tick;
        clock.value = `Tick ${status.tick} / ${status.lastTick}`;
        play.textContent = status.playing ? 'Pause' : 'Play';
        play.disabled = status.firstTick === status.lastTick;
        for (const vehicle of status.vehicles) {
          const { value, jump } = rows.get(vehicle.entity);
          const delivered = vehicle.deliveryTick != null && vehicle.deliveryTick <= status.tick;
          value.textContent = delivered ? `Delivered at ${vehicle.deliveryTick}`
            : status.tick === status.lastTick ? 'No delivery' : 'En route';
          if (jump) jump.setAttribute('aria-current', String(vehicle.deliveryTick === status.tick));
        }
      }
      window.requestAnimationFrame(renderUi);
    };
    window.requestAnimationFrame(renderUi);
  } catch {
    window.clearTimeout(timer);
    message.textContent = 'The Bevy WebGPU viewer could not open this recording.';
  }
}

if (typeof document !== 'undefined') void openReplay();
