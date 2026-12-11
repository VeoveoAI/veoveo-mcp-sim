const palette = [[.20, .83, .70], [1, .57, .26], [.56, .64, 1], [.92, .48, .71]];
const unit = [0, 0, 0, 1];
const clamp = (n, lo, hi) => Math.max(lo, Math.min(hi, n));
const sub = (a, b) => a.map((v, i) => v - b[i]);
const add = (a, b) => a.map((v, i) => v + b[i]);
const scale = (a, n) => a.map(v => v * n);
const dot = (a, b) => a.reduce((result, v, i) => result + v * b[i], 0);
const cross = ([x, y, z], [u, v, w]) => [y*w-z*v, z*u-x*w, x*v-y*u];
const normalize = a => scale(a, 1 / Math.hypot(...a));
const floorPoint = ([x, z], y) => [x, y, z];

function rotate(q, point) {
  const axis = q.slice(0, 3), twice = scale(cross(axis, point), 2);
  return add(point, add(scale(twice, q[3]), cross(axis, twice)));
}

export function composeCollider(pose, collider) {
  const a = normalize(pose.rotationXyzw), b = normalize(collider.rotationXyzw);
  const av = a.slice(0, 3), bv = b.slice(0, 3);
  return {
    position: add(pose.translationM, rotate(a, collider.translationM)),
    rotation: [...add(cross(av, bv), add(scale(av, b[3]), scale(bv, a[3]))), a[3]*b[3] - dot(av, bv)],
  };
}

export function selectedTick(params, last) {
  const all = params.getAll('tick');
  const raw = all[0] ?? '0';
  const tick = Number(raw);
  if (all.length > 1 || !/^(0|[1-9][0-9]*)$/.test(raw) || !Number.isSafeInteger(tick) || tick > last) {
    throw new Error('The recording does not contain that tick.');
  }
  return tick;
}

export function sceneAt(data, tick) {
  const frame = data.frames[tick];
  if (!frame || frame.tick !== tick) throw new Error('The recording does not contain that tick.');
  const routes = new Map();
  for (const change of data.reroutes) {
    if (change.effectiveTick > tick) break;
    routes.set(change.entity, change.destinationXzM);
  }
  let offset = 0;
  return data.vehicles.map((vehicle, index) => {
    let parts = (vehicle.parts ?? []).map(part => {
      const pose = frame.partPoses[offset++];
      const placement = composeCollider(pose, part.colliderPose);
      const cylinder = part.geometry.cylinder;
      return { ...placement, shape: cylinder ? 'cylinder' : 'box', dimensions: cylinder
        ? [cylinder.radiusM, cylinder.halfLengthM, cylinder.radiusM] : part.geometry.cuboid.halfExtentsM };
    });
    if (!parts.length) {
      const pose = frame.poses[index];
      parts = [{ shape: 'box', position: pose.translationM, rotation: normalize(pose.rotationXyzw), dimensions: vehicle.halfExtentsM }];
    }
    const delivery = data.deliveries.find(event => event.entity === vehicle.entity && event.tick <= tick);
    return { entity: vehicle.entity, parts, start: vehicle.startXzM,
      destination: routes.get(vehicle.entity) ?? vehicle.destinationXzM, deliveredAt: delivery?.tick ?? null };
  });
}

function courseBounds(data) {
  const lower = [Infinity, Infinity, Infinity], upper = [-Infinity, -Infinity, -Infinity];
  function include(point, radius = 0) {
    for (let i = 0; i < 3; i++) {
      lower[i] = Math.min(lower[i], point[i] - radius);
      upper[i] = Math.max(upper[i], point[i] + radius);
    }
  }
  const chassis = data.vehicles.map(vehicle => Math.hypot(...vehicle.halfExtentsM));
  const linkRadii = data.vehicles.flatMap(vehicle => (vehicle.parts ?? []).map(part => {
    const cylinder = part.geometry.cylinder;
    const dimensions = cylinder ? [cylinder.radiusM, cylinder.halfLengthM] : part.geometry.cuboid.halfExtentsM;
    return Math.hypot(...dimensions) + Math.hypot(...part.colliderPose.translationM);
  }));
  for (const vehicle of data.vehicles) {
    include(floorPoint(vehicle.startXzM, 0));
    include(floorPoint(vehicle.destinationXzM, 0));
  }
  for (const change of data.reroutes) include(floorPoint(change.destinationXzM, 0));
  for (const frame of data.frames) {
    frame.poses.forEach((pose, index) => include(pose.translationM, chassis[index]));
    (frame.partPoses ?? []).forEach((pose, index) => include(pose.translationM, linkRadii[index]));
  }
  return { center: scale(add(lower, upper), .5), radius: Math.max(1.3, Math.hypot(...sub(upper, lower)) / 2) };
}

function multiply(a, b) {
  return Array.from({ length: 16 }, (_, i) => {
    const row = i % 4, col = i - row;
    return a[row]*b[col] + a[row+4]*b[col+1] + a[row+8]*b[col+2] + a[row+12]*b[col+3];
  });
}

function cameraMatrix(center, angle, elevation, distance, aspect, radius) {
  const ray = [Math.cos(elevation)*Math.sin(angle), Math.sin(elevation), Math.cos(elevation)*Math.cos(angle)];
  const eye = add(center, scale(ray, distance));
  const side = normalize(cross([0, 1, 0], ray)), up = cross(ray, side);
  const view = [side[0], up[0], ray[0], 0, side[1], up[1], ray[1], 0, side[2], up[2], ray[2], 0,
    -dot(side, eye), -dot(up, eye), -dot(ray, eye), 1];
  const f = 1 / Math.tan(Math.PI / 9), near = Math.max(.001, radius / 1000);
  const far = distance + radius*16, depth = 1 / (near - far);
  const perspective = [f/aspect,0,0,0, 0,f,0,0, 0,0,(far+near)*depth,-1, 0,0,2*far*near*depth,0];
  return multiply(perspective, view);
}

function box() {
  const vertices = [];
  for (const normal of [[1,0,0], [-1,0,0], [0,1,0], [0,-1,0], [0,0,1], [0,0,-1]]) {
    const u = normal[1] ? [1,0,0] : [0,1,0], v = cross(normal, u);
    for (const [x, y] of [[-1,-1],[1,-1],[1,1],[-1,-1],[1,1],[-1,1]]) {
      vertices.push(...add(normal, add(scale(u,x), scale(v,y))), ...normal);
    }
  }
  return vertices;
}

function cylinder() {
  const vertices = [], count = 28;
  const at = (index, height) => [Math.cos(index*2*Math.PI/count), height, Math.sin(index*2*Math.PI/count)];
  for (let i = 0; i < count; i++) {
    for (const [index, height] of [[i,-1],[i+1,-1],[i+1,1],[i,-1],[i+1,1],[i,1]]) {
      vertices.push(...at(index,height), ...at(index,0));
    }
    for (const height of [-1,1]) {
      for (const point of [[0,height,0], at(i,height), at(i+1,height)]) vertices.push(...point, 0,height,0);
    }
  }
  return vertices;
}

const vertex = `#version 300 es
layout(location=0) in vec3 point;
layout(location=1) in vec3 normal;
uniform mat4 camera;
uniform vec3 center, size;
uniform vec4 rotation;
out vec3 world, surface;
vec3 turn(vec3 v) { return v + 2.0 * cross(rotation.xyz, cross(rotation.xyz, v) + rotation.w*v); }
void main() {
  world = center + turn(point*size);
  surface = turn(normal/size);
  gl_Position = camera*vec4(world,1.0);
}`;
const fragment = `#version 300 es
precision highp float;
in vec3 world, surface;
uniform vec3 tint;
uniform bool ground;
out vec4 color;
float gridLine(vec2 at) {
  vec2 band = abs(fract(at-0.5)-0.5) / max(fwidth(at), vec2(0.00001));
  return 1.0-clamp(min(band.x, band.y),0.0,1.0);
}
void main() {
  float light = 0.52+0.48*max(dot(normalize(surface), normalize(vec3(-0.38,0.90,0.26))),0.0);
  vec3 base = tint*light;
  if (ground) {
    base += vec3(0.027,0.051,0.058)*gridLine(world.xz);
    base += vec3(0.029,0.053,0.061)*gridLine(world.xz/5.0);
  }
  color = vec4(base,1.0);
}`;

export function renderer(canvas, data) {
  const gl = canvas.getContext('webgl2', { alpha: false, antialias: true });
  if (!gl) throw new Error('This browser could not start WebGL2.');
  function compile(type, source) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error('The 3D renderer could not start.');
    return shader;
  }
  const program = gl.createProgram();
  for (const shader of [compile(gl.VERTEX_SHADER, vertex), compile(gl.FRAGMENT_SHADER, fragment)]) {
    gl.attachShader(program, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error('The 3D renderer could not start.');
  gl.useProgram(program);
  gl.enable(gl.DEPTH_TEST);
  gl.clearColor(.072, .116, .137, 1);
  const uniforms = Object.fromEntries(['camera','center','size','rotation','tint','ground']
    .map(name => [name, gl.getUniformLocation(program, name)]));
  const geometry = Object.fromEntries(Object.entries({ box: box(), cylinder: cylinder() }).map(([name, vertices]) => {
    const vao = gl.createVertexArray();
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(vertices), gl.STATIC_DRAW);
    for (let i = 0; i < 2; i++) {
      gl.enableVertexAttribArray(i);
      gl.vertexAttribPointer(i, 3, gl.FLOAT, false, 24, i*12);
    }
    return [name, { vao, count: vertices.length/6 }];
  }));
  function mesh(shape, position, dimensions, rotation, color, floor = false) {
    gl.uniform3fv(uniforms.center, position);
    gl.uniform3fv(uniforms.size, dimensions);
    gl.uniform4fv(uniforms.rotation, rotation);
    gl.uniform3fv(uniforms.tint, color);
    gl.uniform1i(uniforms.ground, Number(floor));
    gl.bindVertexArray(geometry[shape].vao);
    gl.drawArrays(gl.TRIANGLES, 0, geometry[shape].count);
  }
  const { center, radius } = courseBounds(data);
  const camera = { angle: .68, elevation: .64, zoom: 1 };
  const reset = () => Object.assign(camera, { angle: .68, elevation: .64, zoom: 1 });
  function draw(scene) {
    const px = Math.min(window.devicePixelRatio || 1, 2);
    const width = Math.max(1, Math.round(canvas.clientWidth*px)), height = Math.max(1, Math.round(canvas.clientHeight*px));
    if (canvas.width !== width || canvas.height !== height) { canvas.width = width; canvas.height = height; }
    gl.viewport(0, 0, width, height);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    const aspect = width / height;
    const fit = Math.atan(Math.min(1, aspect) * Math.tan(Math.PI / 9));
    const distance = 1.15 * radius * camera.zoom / Math.sin(fit);
    gl.uniformMatrix4fv(uniforms.camera, false, cameraMatrix(center, camera.angle, camera.elevation, distance, aspect, radius));
    const ground = [center[0], -.055, center[2]], spread = radius*10;
    mesh('box', ground, [spread, .05, spread], unit, [.096,.16,.18], true);
    scene.forEach((vehicle, index) => {
      const tint = palette[index], start = floorPoint(vehicle.start,.015), end = floorPoint(vehicle.destination,.015);
      const delta = sub(end, start), distance = Math.hypot(delta[0], delta[2]);
      if (distance > .001) {
        const angle = Math.atan2(-delta[2], delta[0])/2;
        mesh('box', scale(add(start,end),.5), [distance/2,.008,.027], [0,Math.sin(angle),0,Math.cos(angle)], scale(tint,.55));
      }
      mesh('cylinder', start, [.07,.01,.07], unit, scale(tint,.62));
      mesh('cylinder', end, [.22,.017,.22], unit, tint);
      mesh('cylinder', add(end,[0,.019,0]), [.15,.003,.15], unit, vehicle.deliveredAt === null ? [.12,.2,.22] : [.8,1,.91]);
      vehicle.parts.forEach(part => mesh(part.shape, part.position, part.dimensions, part.rotation,
        part.shape === 'cylinder' ? scale(tint,.76) : tint));
    });
  }
  return { draw, reset,
    orbit: (x,y) => { camera.angle -= x*.007; camera.elevation = clamp(camera.elevation+y*.007,.14,1.49); },
    zoom: factor => { camera.zoom = clamp(camera.zoom*factor,.25,8); },
  };
}

function attach(canvas, camera, redraw) {
  let drag;
  canvas.addEventListener('pointerdown', event => {
    if (drag || event.button !== 0) return;
    canvas.setPointerCapture(event.pointerId);
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY };
  });
  canvas.addEventListener('pointermove', event => {
    if (drag?.id !== event.pointerId) return;
    camera.orbit(event.clientX-drag.x,event.clientY-drag.y);
    drag.x = event.clientX; drag.y = event.clientY;
    redraw();
  });
  canvas.addEventListener('lostpointercapture', event => { if (drag?.id === event.pointerId) drag = undefined; });
  canvas.addEventListener('wheel', event => {
    event.preventDefault();
    camera.zoom(Math.exp(clamp(event.deltaY,-150,150)*.003));
    redraw();
  }, { passive: false });
}

function controls(data, initial, canvas, camera) {
  const byId = id => document.getElementById(id);
  const slider = byId('seek'), play = byId('play'), last = data.frames.length-1;
  const steps = data.deliveries.slice().sort((a,b) => a.tick-b.tick);
  const deliveryButtons = steps.map(event => {
    const button = document.createElement('button');
    button.type = 'button';
    button.textContent = `${event.entity} · ${event.tick}`;
    button.setAttribute('aria-label', `Seek to ${event.entity} delivery at tick ${event.tick}`);
    button.addEventListener('click', () => seek(event.tick));
    byId('deliveries').append(button);
    return button;
  });
  if (!steps.length) byId('deliveries').textContent = 'No deliveries recorded';
  const states = data.vehicles.map((vehicle, index) => {
    const row = document.createElement('div'), name = document.createElement('dt'), state = document.createElement('dd');
    name.textContent = vehicle.entity;
    name.dataset.color = index;
    row.append(name, state);
    byId('vehicles').append(row);
    return state;
  });
  let tick = initial, scene, playing = false, start, startTick, animation;
  function select(t) {
    tick = t;
    slider.value = tick;
    slider.setAttribute('aria-valuetext', `Tick ${tick} of ${last}`);
    byId('tick').textContent = `Tick ${tick} / ${last}`;
    scene = sceneAt(data, tick);
    scene.forEach((vehicle, index) => {
      const label = vehicle.deliveredAt !== null ? `Delivered at ${vehicle.deliveredAt}` : tick === last ? 'Stopped' : 'En route';
      if (states[index].textContent !== label) states[index].textContent = label;
    });
    deliveryButtons.forEach((button, index) => button.setAttribute('aria-current', String(steps[index].tick === tick)));
    camera.draw(scene);
  }
  function stop() {
    playing = false;
    if (animation !== undefined) cancelAnimationFrame(animation);
    animation = undefined;
    play.textContent = tick === last && last !== 0 ? 'Replay' : 'Play';
  }
  function seek(t) { select(clamp(t,0,last)); stop(); }
  function advance(now) {
    if (!playing) return;
    const next = Math.min(last, startTick + Math.floor((now-start)*data.ticksPerSecond/1000));
    if (next > tick) select(next);
    if (next < last) animation = requestAnimationFrame(advance);
    else stop();
  }
  function toggle() {
    if (playing) { stop(); return; }
    if (last === 0) return;
    if (tick === last) select(0);
    start = performance.now(); startTick = tick; playing = true;
    play.textContent = 'Pause';
    animation = requestAnimationFrame(advance);
  }
  const redraw = () => camera.draw(scene);
  function changeView(action) { action(); redraw(); }
  slider.max = last;
  play.disabled = slider.disabled = last === 0;
  play.addEventListener('click', toggle);
  slider.addEventListener('input', () => seek(Number(slider.value)));
  byId('reset').addEventListener('click', () => changeView(camera.reset));
  byId('zoom-in').addEventListener('click', () => changeView(() => camera.zoom(.8)));
  byId('zoom-out').addEventListener('click', () => changeView(() => camera.zoom(1.25)));
  canvas.addEventListener('keydown', event => {
    const commands = {
      ' ': toggle, ArrowLeft: () => seek(tick-1), ArrowRight: () => seek(tick+1), Home: () => seek(0), End: () => seek(last),
      '+': () => changeView(() => camera.zoom(.8)), '-': () => changeView(() => camera.zoom(1.25)),
      r: () => changeView(camera.reset),
    };
    if (!Object.hasOwn(commands,event.key) || event.altKey || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    commands[event.key]();
  });
  for (const id of ['camera','camera-help','vehicles','transport']) byId(id).hidden = false;
  seek(initial);
  attach(canvas,camera,redraw);
  new ResizeObserver(redraw).observe(canvas);
  canvas.addEventListener('webglcontextlost', () => {
    stop();
    for (const id of ['camera','camera-help','vehicles','transport']) byId(id).hidden = true;
    const status = byId('load-state');
    status.textContent = 'The 3D renderer stopped. Reopen the replay to continue.';
    status.hidden = false;
  });
}

async function boot() {
  const status = document.getElementById('load-state');
  try {
    const response = await fetch(`${location.pathname}/recording${location.search}`, {
      credentials: 'same-origin', cache: 'no-store', redirect: 'error',
    });
    if (!response.ok || !response.headers.get('content-type')?.startsWith('application/json')) {
      status.textContent = 'This recording or requested tick is unavailable.';
      return;
    }
    const data = await response.json();
    const tick = selectedTick(new URLSearchParams(location.search), data.frames.length-1);
    const canvas = document.getElementById('view');
    controls(data,tick,canvas,renderer(canvas,data));
    status.hidden = true;
  } catch {
    status.textContent = 'The 3D replay could not open. Check access and WebGL2 support, then reload.';
  }
}

if (typeof document !== 'undefined') void boot();
