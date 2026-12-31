// The lake as a 3D scene behind the start page. The page scrolls as any other. This looks where
// it is, and shows what belongs there:
//
//   0  dusk    Farpane's window over the lake
//   1          "Connect": the Mac's screen grows to the whole window, and plays a real session
//   2  night   more screens come out of the water, and the virtual one changes its size
//   3          files fly to the Mac and back
//   4  dawn    the settings slide up
//
// Colors are those of the page and are never converted, so that both look the same.
import {
  CanvasTexture, Color, ColorManagement, DoubleSide, Group, LinearFilter, LinearMipmapLinearFilter, LinearSRGBColorSpace,
  Mesh, MeshBasicMaterial, NoColorSpace, PerspectiveCamera, Plane, PlaneGeometry, Raycaster, Scene, ShaderMaterial,
  Shape, ShapeGeometry, type Texture, TextureLoader, Vector2, Vector3, Vector4, VideoTexture, WebGLRenderer,
} from "three";
import { Reflector } from "three/addons/objects/Reflector.js";
import settingsPicture from "../../../docs/images/settings-light.webp";
import lakePicture from "../assets/lake.webp";
import sessionVideo from "../assets/session.mp4?url";
import sessionPicture from "../assets/session.webp";
import startPicture from "../assets/window.webp";

ColorManagement.enabled = false;

const clamp = (x: number, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const mix = (a: number, b: number, t: number) => a + (b - a) * t;
const ease = (x: number) => { const t = clamp(x); return t * t * (3 - 2 * t); };
/** 1 at step `at`, and 0 from `width` steps away. */
const near = (p: number, at: number, width = 1) => ease(1 - Math.abs(p - at) / width);
/** The value for a place between two steps. */
const along = (values: number[], p: number) => {
  const i = clamp(Math.floor(p), 0, values.length - 2);
  return mix(values[i], values[i + 1], ease(p - i));
};

// --- colors, from the horizon up and at dusk, at night and at dawn ---
const skies = [
  ["#e59d84", "#6b5a83", "#2c3560", "#12172c"],
  ["#46508a", "#2a3364", "#181f42", "#0c1023"],
  ["#ffc79c", "#d98f94", "#6d6a9c", "#27345f"],
].map((sky) => sky.map((color) => new Color(color)));
const hills = {
  far: [["#6c6796", "#b98292"], ["#262f5c", "#3a447a"], ["#8d7ba6", "#e3a093"]],
  middle: [["#4b4d80", "#8d6a8b"], ["#1c2449", "#2b3563"], ["#665f92", "#b98292"]],
  near: [["#2b3463", "#4d4670"], ["#121936", "#1b2347"], ["#3b4376", "#6d5b85"]],
};
const water = ["#2a2f57", "#0f1530", "#4a4a7c"].map((color) => new Color(color));

/** Blend three colors by the time of day: 0 dusk, 1 night, 2 dawn. */
function byTime(target: Color, colors: Color[], time: number) {
  const i = Math.min(1, Math.floor(time));
  return target.copy(colors[i]).lerp(colors[i + 1], time - i);
}

const noise = /* glsl */ `
  float hash(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
  float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
    return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
  }`;

function makeSky() {
  const uniforms = {
    colors: { value: skies[0].map((color) => color.clone()) },
    sun: { value: new Vector3() },
    sunColor: { value: new Color("#ffe1b3") },
    moon: { value: new Vector3() },
    night: { value: 0 },
    time: { value: 0 },
  };
  const sky = new Mesh(new PlaneGeometry(400, 130), new ShaderMaterial({
    uniforms,
    depthWrite: false,
    vertexShader: "varying vec3 at; void main() { at = (modelMatrix * vec4(position, 1.)).xyz; gl_Position = projectionMatrix * viewMatrix * vec4(at, 1.); }",
    fragmentShader: /* glsl */ `
      uniform vec3 colors[4], sun, moon, sunColor; uniform float night, time; varying vec3 at; ${noise}
      void main() {
        float h = max(at.y, 0.) / 46.;
        vec3 c = mix(colors[0], colors[1], smoothstep(.03, .34, h));
        c = mix(c, colors[2], smoothstep(.22, .62, h));
        c = mix(c, colors[3], smoothstep(.55, 1., h));
        // Long, flat clouds, as in the app's landscape.
        float cloud = noise(vec2(at.x * .035 + time * .012, at.y * .42)) * noise(vec2(at.x * .09 - time * .008, at.y * .9 + 7.));
        c = mix(c, colors[1] * 1.12, smoothstep(.34, .4, cloud) * .34 * smoothstep(4., 14., at.y) * smoothstep(46., 26., at.y) * (1. - night * .6));
        // Stars.
        vec2 cell = at.xy * .9; vec2 id = floor(cell); float r = hash(id);
        vec2 star = vec2(hash(id + 3.1), hash(id + 8.7)) * .7 + .15;
        float glow = smoothstep(.09 * fract(r * 71.) + .03, 0., length(fract(cell) - star));
        c += step(.8, r) * glow * night * smoothstep(5., 16., at.y) * (.65 + .35 * sin(time * (1. + r * 2.) + r * 60.));
        float d = distance(at.xy, sun.xy);
        c = mix(c, sunColor, .2 * exp(-max(d - sun.z, 0.) * .16) * (1. - night));
        c = mix(c, sunColor, smoothstep(sun.z + .06, sun.z - .06, d));
        // A crescent.
        float m = distance(at.xy, moon.xy), bite = distance(at.xy, moon.xy + vec2(1.05, .55));
        c = mix(c, vec3(1., .95, .86), smoothstep(moon.z + .05, moon.z - .05, m) * smoothstep(moon.z - .1, moon.z + .05, bite) * night);
        gl_FragColor = vec4(c, 1.);
      }`,
  }));
  sky.position.set(0, 55, -70);
  sky.renderOrder = -10;
  return { sky, uniforms };
}

function makeHill(z: number, height: (x: number) => number, colors: string[][]) {
  const shape = new Shape();
  shape.moveTo(-160, -4);
  for (let x = -160; x <= 160; x += 1) shape.lineTo(x, height(x));
  shape.lineTo(160, -4);
  const [tops, feet] = [0, 1].map((i) => colors.map((pair) => new Color(pair[i])));
  const uniforms = { top: { value: tops[0].clone() }, foot: { value: feet[0].clone() }, tall: { value: 7 } };
  const hill = new Mesh(new ShapeGeometry(shape), new ShaderMaterial({
    uniforms,
    vertexShader: "varying float h; void main() { h = position.y; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }",
    fragmentShader: "uniform vec3 top, foot; uniform float tall; varying float h; void main() { gl_FragColor = vec4(mix(foot, top, clamp(h / tall, 0., 1.)), 1.); }",
  }));
  hill.position.z = z;
  return { hill, paint: (time: number) => { byTime(uniforms.top.value, tops, time); byTime(uniforms.foot.value, feet, time); } };
}

/** A shore with trees, cut out of paper like the one in the icon. */
function makeShore(side: 1 | -1, trees: [number, number][]) {
  const group = new Group();
  const land = new Shape();
  land.moveTo(0, -1);
  land.lineTo(0, 0.75);
  land.bezierCurveTo(2.2, 0.8, 3.6, 0.42, 6.4, -0.12);
  land.lineTo(6.4, -1);
  const ground = new MeshBasicMaterial({ color: "#151d40", side: DoubleSide });
  const wood = new MeshBasicMaterial({ color: "#0f1633", side: DoubleSide });
  group.add(new Mesh(new ShapeGeometry(land, 24), ground));
  for (const [x, size] of trees) {
    const tree = new Shape();
    for (const [i, [px, py]] of [[-.06, 0], [-.06, .16], [-.42, .16], [-.2, .52], [-.33, .52], [-.12, .86], [-.22, .86], [0, 1.3], [.22, .86], [.12, .86], [.33, .52], [.2, .52], [.42, .16], [.06, .16], [.06, 0]].entries()) {
      tree[i ? "lineTo" : "moveTo"](px * size, py * size);
    }
    const mesh = new Mesh(new ShapeGeometry(tree), wood);
    mesh.position.set(x, 0.62 - x * 0.06, 0.05 + x * 0.01);
    group.add(mesh);
  }
  group.scale.x = side;
  return group;
}

const RINGS = 6;
function makeWater(size: Vector2) {
  const lake = new Reflector(new PlaneGeometry(400, 90), {
    textureWidth: size.x,
    textureHeight: size.y,
    clipBias: 0.002,
    multisample: 2,
    shader: {
      name: "Lake",
      uniforms: {
        color: { value: null }, tDiffuse: { value: null }, textureMatrix: { value: null },
        deep: { value: new Color() }, light: { value: new Color() }, time: { value: 0 },
        rings: { value: Array.from({ length: RINGS }, () => new Vector3(0, 0, -100)) },
      },
      vertexShader: `uniform mat4 textureMatrix; varying vec4 uvp; varying vec3 at;
        void main() { uvp = textureMatrix * vec4(position, 1.); at = (modelMatrix * vec4(position, 1.)).xyz; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }`,
      fragmentShader: /* glsl */ `
        uniform sampler2D tDiffuse; uniform vec3 deep, light, rings[${RINGS}]; uniform float time; varying vec4 uvp; varying vec3 at; ${noise}
        void main() {
          float away = distance(cameraPosition.xz, at.xz);
          // Ripples are wide and flat, and fade out with the distance.
          vec2 p = at.xz * vec2(.55, 2.6);
          float n = noise(p + vec2(time * .22, time * .5)) + .5 * noise(p * 2.3 - vec2(time * .4, time * .25)) - .75;
          float ring = 0.;
          for (int i = 0; i < ${RINGS}; i++) {
            float age = time - rings[i].z, d = distance(at.xz, rings[i].xy);
            ring += sin(d * 9. - age * 8.) * exp(-abs(d - age * .9) * 3.2) * exp(-age * 1.1) * step(0., age);
          }
          float wave = n * .034 / (1. + away * .035) + ring * .02;
          vec2 uv = uvp.xy / uvp.w + vec2(wave * .55, wave * 1.5);
          vec3 mirror = texture2D(tDiffuse, clamp(uv, .001, .999)).rgb;
          float flatness = smoothstep(2., 26., away);
          vec3 c = mix(mix(deep, mirror, .58), mirror, flatness);
          c += light * (smoothstep(.36, .44, n) * .06 + max(ring, 0.) * .16) * (1. - flatness);
          gl_FragColor = vec4(c, 1.);
        }`,
    },
  });
  lake.rotation.x = -Math.PI / 2;
  // From behind the camera to the sky, and no further.
  lake.position.z = -25;
  return { lake, uniforms: (lake.material as ShaderMaterial).uniforms };
}

/** A flat screen with round corners that shows up to three pictures. */
function makeScreen(pictures: { base: Texture; session?: Texture; settings?: Texture }, cover = false) {
  const uniforms = {
    base: { value: pictures.base },
    session: { value: pictures.session ?? pictures.base },
    settings: { value: pictures.settings ?? pictures.base },
    size: { value: new Vector2(1, 1) },
    connected: { value: 0 },
    slid: { value: 0 },
    cover: { value: cover ? 1 : 0 },
    edge: { value: new Vector4(1, 0.706, 0.541, 0) },
    dim: { value: 0 },
    alpha: { value: 1 },
  };
  const mesh = new Mesh(new PlaneGeometry(1, 1), new ShaderMaterial({
    uniforms,
    transparent: true,
    side: DoubleSide,
    vertexShader: "varying vec2 at; void main() { at = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }",
    fragmentShader: /* glsl */ `
      uniform sampler2D base, session, settings; uniform vec2 size; uniform vec4 edge; uniform float connected, slid, cover, dim, alpha; varying vec2 at;
      float box(vec2 p, vec2 half_, float r) { vec2 q = abs(p) - half_ + r; return length(max(q, 0.)) + min(max(q.x, q.y), 0.) - r; }
      void main() {
        vec2 p = (at - .5) * size;
        float d = box(p, size * .5, .1), soft = fwidth(d);
        // The wallpaper fills a screen of any shape.
        vec2 crop = vec2(min(1., (size.x / size.y) / (16. / 9.)), min(1., (16. / 9.) / (size.x / size.y)));
        vec3 c = texture2D(base, mix(at, (at - .5) * crop + .5, cover)).rgb;
        if (connected > 0.) {
          // From the place of the main screen in the start window to the whole window.
          vec4 r = mix(vec4(.0345, .313, .519, .733), vec4(0., 0., 1., 1.), smoothstep(.12, 1., connected));
          vec2 inner = (at - r.xy) / (r.zw - r.xy);
          float e = box((inner - .5) * (r.zw - r.xy) * size, (r.zw - r.xy) * size * .5, .08);
          c = mix(c, texture2D(session, clamp(inner, 0., 1.)).rgb, smoothstep(soft, -soft, e) * smoothstep(0., .22, connected));
        }
        if (slid > 0.) c = mix(c, texture2D(settings, vec2(at.x, at.y + (1. - slid) * .25)).rgb, smoothstep(slid + .002, slid - .002, at.y * 1.004) );
        c = mix(c, edge.rgb, edge.a * smoothstep(-.045 - soft, -.045, d));
        gl_FragColor = vec4(mix(c, vec3(.07, .09, .17), dim), alpha * smoothstep(soft, -soft, d));
      }`,
  }));
  const resize = (width: number, height: number) => { mesh.scale.set(width, height, 1); uniforms.size.value.set(width, height); };
  return { mesh, uniforms, resize };
}

/** The things that fly over the lake: pictures, a text and a folder. */
function paper(kind: number) {
  const canvas = document.createElement("canvas");
  canvas.width = 256; canvas.height = 256;
  const c = canvas.getContext("2d")!;
  const box = (x: number, y: number, w: number, h: number, r: number, fill: string) => { c.fillStyle = fill; c.beginPath(); c.roundRect(x, y, w, h, r); c.fill(); };
  if (kind === 0) {
    box(28, 60, 90, 50, 14, "#e59d84"); box(28, 78, 200, 130, 16, "#ffb48a");
  } else if (kind === 1) {
    box(48, 20, 160, 216, 14, "#f4f3f8");
    for (const [i, w] of [110, 86, 104, 60].entries()) box(72, 58 + i * 38, w, 13, 6, i ? "#b9bdd4" : "#2c3560");
  } else {
    box(16, 48, 224, 160, 14, "#f4f3f8");
    c.save(); c.beginPath(); c.roundRect(28, 60, 200, 136, 6); c.clip();
    const sky = c.createLinearGradient(0, 60, 0, 150);
    for (const [i, color] of (kind === 2 ? ["#2c3560", "#e59d84"] : ["#6fb3d8", "#cfe6ee"]).entries()) sky.addColorStop(i, color);
    c.fillStyle = sky; c.fillRect(28, 60, 200, 136);
    c.fillStyle = "#ffe1b3"; c.beginPath(); c.arc(160, 140, 24, 0, 7); c.fill();
    c.fillStyle = kind === 2 ? "#6b5a83" : "#4f9a80"; c.beginPath(); c.moveTo(28, 150); c.quadraticCurveTo(90, 96, 228, 150); c.lineTo(228, 160); c.lineTo(28, 160); c.fill();
    c.fillStyle = kind === 2 ? "#7d5d7c" : "#2d83a3"; c.fillRect(28, 156, 200, 40);
    c.restore();
  }
  const texture = new CanvasTexture(canvas);
  texture.colorSpace = NoColorSpace;
  return texture;
}

export async function open(stage: HTMLElement) {
  const load = async (picture: ImageMetadata) => {
    const texture = await new TextureLoader().loadAsync(picture.src);
    texture.colorSpace = NoColorSpace;
    texture.minFilter = LinearMipmapLinearFilter;
    texture.anisotropy = 8;
    return texture;
  };
  const [startTexture, stillTexture, settingsTexture, lakeTexture] = await Promise.all([startPicture, sessionPicture, settingsPicture, lakePicture].map(load));

  await document.fonts.ready;

  const renderer = new WebGLRenderer({ antialias: true, powerPreference: "high-performance" });
  renderer.outputColorSpace = LinearSRGBColorSpace;
  renderer.domElement.setAttribute("aria-hidden", "true");
  stage.prepend(renderer.domElement);
  // A browser that cannot do this gets the plain page back.
  let broken = false;
  renderer.debug.onShaderError = () => { broken = true; };
  renderer.domElement.addEventListener("webglcontextlost", () => document.documentElement.classList.remove("alive"));

  // The scene makes the page longer. Whoever is further down already, or came to #download, stays there.
  const read = document.elementFromPoint(innerWidth / 2, innerHeight / 3)?.closest("section");
  const was = read?.getBoundingClientRect().top ?? 0;
  document.documentElement.classList.add("alive");
  if (read && scrollY > 0) scrollBy({ top: read.getBoundingClientRect().top - was, behavior: "instant" });

  const scene = new Scene();
  const camera = new PerspectiveCamera(34, 1, 0.1, 200);
  const { sky, uniforms: skyIs } = makeSky();
  // They leave a gap where the sun goes down, which each sees from another distance.
  const sunAt = () => (upright ? 0 : -9.8);
  const wave = (a: number, b: number, c: number, gap: number) => (x: number) =>
    (a + b * Math.sin(x * 0.045 + c) + b * 0.5 * Math.sin(x * 0.11 + c * 2.3)) * mix(0.12, 1, ease((Math.abs(x - gap) - 3) / 17));
  const range = [
    makeHill(-58, wave(6, 2.5, 0.7, -8.3), hills.far),
    makeHill(-44, wave(3, 1.9, 2.4, -5.5), hills.middle),
    makeHill(-32, (x) => 3.1 * Math.pow(clamp((Math.abs(x + 4) - 6) / 26), 0.8) - 0.4 + 0.35 * Math.sin(x * 0.3), hills.near),
  ];
  const { lake, uniforms: lakeIs } = makeWater(new Vector2(1024, 1024));
  const left = makeShore(1, [[0.55, 1.5], [1.15, 2.2], [1.85, 1.6], [2.6, 1.1]]);
  const right = makeShore(-1, [[0.7, 1.25], [1.3, 1.7]]);
  scene.add(sky, ...range.map(({ hill }) => hill), lake, left, right);

  // --- the window, the other screens and the files ---
  const things = new Group();
  scene.add(things);
  const window_ = makeScreen({ base: startTexture, session: stillTexture, settings: settingsTexture });
  const second = makeScreen({ base: lakeTexture }, true);
  const virtual = makeScreen({ base: lakeTexture }, true);
  things.add(window_.mesh, second.mesh, virtual.mesh);
  virtual.uniforms.edge.value.w = 1;
  const papers = Array.from({ length: 9 }, (_, i) => {
    const mesh = new Mesh(new PlaneGeometry(1, 1), new MeshBasicMaterial({ map: paper(i % 4), transparent: true, side: DoubleSide, depthWrite: false }));
    mesh.renderOrder = 5;
    things.add(mesh);
    return { mesh, start: i / 9, out: i % 3 === 2, side: ((i * 0.618) % 1) * 2 - 1 };
  });

  const video = document.createElement("video");
  Object.assign(video, { src: sessionVideo, muted: true, loop: true, playsInline: true, preload: "auto" });
  video.addEventListener("playing", () => {
    const moving = new VideoTexture(video);
    moving.colorSpace = NoColorSpace;
    moving.minFilter = LinearFilter;
    window_.uniforms.session.value = moving;
  }, { once: true });

  // --- how it lies on the page ---
  const steps = [...document.querySelectorAll<HTMLElement>(".journey > section")];
  const links = document.querySelector(".hero .get");
  let upright = false;
  let sharp = Math.min(devicePixelRatio, 1.75);
  const base = { x: 0, y: 0, scale: 1, look: 0 };
  function lay() {
    const { clientWidth: width, clientHeight: height } = stage;
    renderer.setPixelRatio(sharp);
    renderer.setSize(width, height, false);
    camera.aspect = width / height;
    // The styles follow this too: the window is beside the text, or under it.
    upright = width < 640 || camera.aspect < 1.15;
    document.documentElement.classList.toggle("beside", !upright);
    camera.fov = upright ? 46 : 34;
    camera.updateProjectionMatrix();
    const reflected = Math.min(sharp, 1);
    lake.getRenderTarget().setSize(Math.round(width * reflected), Math.round(height * reflected));
    // What is to be seen 12 units away.
    const tall = 2 * 12 * Math.tan((camera.fov * Math.PI) / 360);
    const wide = tall * camera.aspect;
    base.scale = upright ? (wide * 0.94) / 7.2 : Math.min((wide * 0.56) / 7.2, 0.94);
    base.x = upright ? 0 : wide * 0.5 - wide * 0.045 - 3.6 * base.scale;
    base.y = upright ? 0.1 : 0;
    // The text gets the room that the window leaves.
    const edge = (0.5 + (base.x - 3.6 * base.scale) / wide) * width;
    document.documentElement.style.setProperty("--column", `${Math.round(edge - Math.max(24, width * 0.025))}px`);
    // On a phone the window begins under the text of the hero, however long that is.
    const top = base.y + base.scale * (7.2 / (1456 / 940) + 0.42);
    const text = links ? links.getBoundingClientRect().bottom - stage.parentElement!.getBoundingClientRect().top : 0;
    // Elsewhere it stays under the menu.
    base.look = upright ? top - ((height / 2 - text - 30) * tall) / height : Math.max(1.75, top - ((height / 2 - 100) * tall) / height);
    // Both stand behind the window.
    left.position.set(-wide * 0.62, 0, -1.6);
    right.position.set(wide * 0.68, 0, -2.4);
    const size = upright ? 0.55 : 0.8;
    left.scale.setScalar(size);
    right.scale.set(-size, size, size);
  }
  lay();

  /** Which step is in the middle of the screen, with what is between two. */
  function place() {
    const middle = innerHeight / 2;
    const centers = steps.map((step) => { const box = step.getBoundingClientRect(); return box.top + box.height / 2; });
    if (centers[0] >= middle) return 0;
    for (let i = 1; i < centers.length; i++) {
      if (centers[i] >= middle) return i - (centers[i] - middle) / (centers[i] - centers[i - 1]);
    }
    return centers.length - 1;
  }

  // --- the pointer moves the camera a little, and the water ---
  const pointer = new Vector2();
  const looks = new Vector2();
  const ray = new Raycaster();
  const surface = new Plane(new Vector3(0, 1, 0), 0);
  const hit = new Vector3();
  let ringAt = 0;
  let ringTime = -1;
  const drop = (x: number, z: number, now: number) => { (lakeIs.rings.value as Vector3[])[ringAt++ % RINGS].set(x, z, now); };
  addEventListener("pointermove", (event) => {
    if (event.pointerType === "touch") return;
    pointer.set((event.clientX / innerWidth) * 2 - 1, 1 - (event.clientY / innerHeight) * 2);
    if (clock - ringTime < 0.22) return;
    ray.setFromCamera(pointer, camera);
    if (ray.ray.intersectPlane(surface, hit) && hit.distanceTo(camera.position) < 26) { drop(hit.x, hit.z, clock); ringTime = clock; }
  }, { passive: true });

  let clock = 0;
  let step = place();
  let risen = [false, false];
  const look = new Vector3();

  function draw(delta: number) {
    clock += delta;
    step += (place() - step) * (1 - Math.exp(-delta * 5));
    looks.lerp(pointer, 1 - Math.exp(-delta * 2.5));
    const p = step;
    const dawned = ease(clock / 2.8);

    // The time of day.
    const day = along([0, 0.12, 1, 1, 2], p);
    const night = near(day, 1, 0.9);
    for (const [i, color] of skyIs.colors.value.entries()) byTime(color, skies.map((sky) => sky[i]), day);
    skyIs.night.value = night;
    skyIs.time.value = clock;
    skyIs.sun.value.set(sunAt(), p < 2.6 ? mix(-4, 2.2, dawned) - 9 * ease(p / 1.7) : mix(-6, 1.6, ease((p - 2.9) / 1.1)), 3.9);
    skyIs.moon.value.set(upright ? 7 : -14, mix(6, 19, ease((p - 1) / 1.6)), 1.9);
    for (const { paint } of range) paint(day);
    byTime(lakeIs.deep.value, water, day);
    byTime(lakeIs.light.value, skies.map((sky) => sky[0]), day);
    lakeIs.time.value = clock;

    // The window.
    const connected = ease((p - 0.3) / 0.6);
    const settings = ease((p - 3.35) / 0.5);
    window_.uniforms.connected.value = connected;
    window_.uniforms.slid.value = settings;
    const width = along([7.2, 7.2, 4.5, 6, 7.2], p);
    window_.resize(width, width / mix(mix(1456 / 940, 1440 / 838, connected), 1457 / 941, settings));
    const bob = (at: number) => Math.sin(clock * 0.8 + at) * 0.045;
    const many = near(p, 2, 0.85);
    const files = ease(near(p, 3, 0.62) * 1.6);
    const rest = window_.uniforms.size.value.y / 2 + 0.42;
    window_.mesh.position.set(-1.3 * many + 0.45 * files, rest + bob(0) + 0.3 * many, 0.35 * near(p, 1, 0.8) - 0.6 * many);
    window_.mesh.rotation.set(-looks.y * 0.03, looks.x * 0.05 + along([-0.1, 0, 0.14, -0.3, -0.05], p), 0);

    // More screens come up beside it, with a splash.
    for (const [i, one] of [second, virtual].entries()) {
      const up = ease((p - 1.3 - i * 0.17) / 0.42) * ease((2.72 - i * 0.08 - p) / 0.36);
      one.mesh.visible = up > 0.001;
      const beat = clock * 0.45;
      const shapes: [number, number][] = [[2.15, 1.21], [2.7, 1.13], [1.6, 1.2], [2.3, 1.44]];
      const [a, b] = [shapes[Math.floor(beat) % 4], shapes[(Math.floor(beat) + 1) % 4]];
      const t = ease(((beat % 1) - 0.62) / 0.38);
      const [w, h] = i ? [mix(a[0], b[0], t), mix(a[1], b[1], t)] : [1.5, 2.67];
      one.resize(w, h);
      one.mesh.position.set(i ? 2.3 : 1.95, mix(-h, h / 2 + (i ? 0.3 : 0.75), up) + bob(i + 1), i ? 0.95 : -0.5);
      one.mesh.rotation.set(0, -0.2 + looks.x * 0.05, 0);
      if (up > 0.12 !== risen[i]) {
        risen[i] = !risen[i];
        one.mesh.getWorldPosition(hit);
        drop(hit.x, hit.z, clock); drop(hit.x + 0.5, hit.z + 0.1, clock + 0.12);
      }
    }

    // Files fly in an arc between the viewer and the Mac.
    for (const { mesh, start, out, side } of papers) {
      const t = (start + clock * 0.085) % 1;
      const s = out ? 1 - t : t;
      const u = 1 - s;
      mesh.visible = files > 0.02;
      mesh.position.set(
        u * u * (0.2 + side * 2) + 2 * u * s * (-0.9 + side * 2.4) + s * s * (0.6 + side * 1.6),
        u * u * 0.15 + 2 * u * s * 3.9 + s * s * rest + side * 0.4,
        u * u * 6 + 2 * u * s * 3.4 + s * s * 0.15,
      );
      mesh.rotation.set(0.15 * Math.sin(clock + start * 9), 0.5 * u, side * 0.35 + 0.25 * Math.sin(clock * 0.9 + start * 20));
      mesh.scale.setScalar(0.8 * files * ease(t / 0.12) * ease((1 - t) / 0.14));
    }

    things.position.set(base.x, base.y, 0);
    things.scale.setScalar(base.scale);
    camera.position.set(along([0, 0.25, -0.5, -1.3, 0], p) + looks.x * 0.35, along([1.25, 1.45, 2.3, 1.7, 1.35], p) + looks.y * 0.18, along([12, 11.9, 12.4, 12, 12], p));
    look.set(along([0, 0.05, 0, 0.1, 0], p), along(upright ? [base.look, 0.5, 0.7, 0.7, 0.5] : [base.look, 1.8, 1.65, 1.95, 1.8], p), 0);
    camera.lookAt(look);
    renderer.render(scene, camera);

    const plays = !still && p > 0.25 && p < 3.9;
    if (plays && video.paused) video.play().catch(() => {});
    else if (!plays && !video.paused) video.pause();
  }

  // --- it runs only while somebody can see it ---
  let last = 0;
  let frame = 0;
  let slow = 0;
  let seen = true;
  let still = false;
  function tick(now: number) {
    frame = requestAnimationFrame(tick);
    const passed = (now - last) / 1000;
    last = now;
    // The first one can be from before the start.
    draw(clamp(passed, 0, 0.05));
    // A PC that cannot keep up gets a coarser picture, and one that is far too slow gets a still one.
    const coarse = sharp <= 0.75;
    slow = clamp(slow + (passed > (coarse ? 0.06 : 0.024) && passed < 1 ? Math.max(1, passed * 40) : -0.5), 0, 90);
    if (slow < 90) return;
    slow = 0;
    if (coarse) { still = true; run(); }
    else { sharp = Math.max(0.75, sharp * 0.75); lay(); draw(0); }
  }
  function run() {
    const goes = seen && !document.hidden && !still;
    if (goes === (frame !== 0)) return;
    if (goes) { last = performance.now(); frame = requestAnimationFrame(tick); }
    else { cancelAnimationFrame(frame); frame = 0; video.pause(); }
  }
  new IntersectionObserver(([entry]) => { seen = entry.isIntersecting; run(); }).observe(stage);
  document.addEventListener("visibilitychange", run);
  // It goes to the next step, and from the last one to the rest of the page.
  stage.querySelector("button")?.addEventListener("click", () => {
    const next = steps[Math.floor(place() + 0.1) + 1];
    if (next) next.scrollIntoView({ block: "center", behavior: "smooth" });
    else document.querySelector(".journey + *")?.scrollIntoView({ behavior: "smooth" });
  });
  // While it is still, scrolling still shows what belongs to each place.
  addEventListener("scroll", () => { if (still && seen) { step = place(); draw(0); } }, { passive: true });

  draw(0);
  if (broken) throw new Error("A shader does not compile");
  // A new size empties the picture, so it is drawn again also while it is still.
  new ResizeObserver(() => { lay(); draw(0); }).observe(stage);
  run();
}
