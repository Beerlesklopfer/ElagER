<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Standalone 3D view of a CAD file from the document folders: GLB, STL, OBJ and
  // STEP are read in the browser (STEP with OpenCascade compiled to WebAssembly,
  // occt-import-js, in a Web Worker); for a SolidCraft design or FreeCAD file the server hands over
  // the mesh of the same name lying next to it. three.js and OpenCascade are loaded
  // only when a model is opened.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';

  let { path } = $props();

  let host = $state();
  let status = $state('idle'); // idle | loading | ready | error
  let error = $state('');
  let meshFile = $state('');
  let dims = $state(null); // [x, y, z] in mm
  let view = null; // { setView, dispose }
  // the STEP worker running for the current model, terminated when the model changes
  let stepWorker = null;
  // largest STEP file triangulated in the browser (the server checks the same, MAX_STEP)
  const MAX_STEP = 50 * 1024 * 1024;

  $effect(() => {
    const p = path;
    if (!p || !host) return;
    let cancelled = false;
    status = 'loading';
    error = '';
    // nothing of the previous model while this one loads or fails
    dims = null;
    meshFile = '';
    (async () => {
      try {
        const [res, three] = await Promise.all([api.raw(`/files/model${qs({ path: p })}`), loadThree()]);
        const kind = res.headers.get('X-ElageR-Mesh') || 'glb';
        if (kind === 'step' && Number(res.headers.get('Content-Length') || 0) > MAX_STEP) {
          res.body?.cancel();
          throw new Error(t('model3d.step_too_big', { mb: MAX_STEP / 1024 / 1024 }));
        }
        const buf = await res.arrayBuffer();
        if (cancelled) return;
        meshFile = decodeURIComponent(res.headers.get('X-ElageR-Mesh-File') || '');
        view = await mount(three, kind, buf, () => cancelled);
        if (cancelled) { view.dispose(); view = null; return; }
        status = 'ready';
      } catch (e) {
        if (!cancelled) { status = 'error'; error = e.message; }
      }
    })();
    return () => { cancelled = true; stepWorker?.terminate(); stepWorker = null; view?.dispose(); view = null; };
  });

  async function loadThree() {
    const [THREE, { GLTFLoader }, { STLLoader }, { OBJLoader }, { OrbitControls }, { RoomEnvironment }] = await Promise.all([
      import('three'),
      import('three/addons/loaders/GLTFLoader.js'),
      import('three/addons/loaders/STLLoader.js'),
      import('three/addons/loaders/OBJLoader.js'),
      import('three/addons/controls/OrbitControls.js'),
      import('three/addons/environments/RoomEnvironment.js'),
    ]);
    return { THREE, GLTFLoader, STLLoader, OBJLoader, OrbitControls, RoomEnvironment };
  }

  // OpenCascade (about 7.6 MB of WebAssembly) triangulates a STEP file in a Web Worker
  // that ends after this one file, so the page stays responsive and its memory is freed
  function readStep(buf) {
    return new Promise((resolve, reject) => {
      const w = new Worker(new URL('../lib/occt.worker.js', import.meta.url), { type: 'module' });
      stepWorker = w;
      const end = () => { w.terminate(); if (stepWorker === w) stepWorker = null; };
      w.onmessage = (ev) => {
        end();
        if (ev.data.ok) resolve(ev.data.meshes);
        else reject(new Error(ev.data.error ? `${t('model3d.step_failed')} (${ev.data.error})` : t('model3d.step_failed')));
      };
      w.onerror = (e) => { end(); reject(new Error(e.message || t('model3d.step_failed'))); };
      w.postMessage(buf, [buf]);
    });
  }

  // glTF is Y-up (SolidCraft and KiCad convert on export); STL, OBJ and STEP from CAD
  // tools are Z-up in millimetres and are turned upright here.
  async function load({ THREE, GLTFLoader, STLLoader, OBJLoader }, kind, buf) {
    const material = (color) => new THREE.MeshStandardMaterial({ color: color ?? 0xb9c2bd, metalness: 0.05, roughness: 0.6 });
    if (kind === 'step') {
      const meshes = await readStep(buf);
      const g = new THREE.Group();
      for (const m of meshes) {
        const geo = new THREE.BufferGeometry();
        geo.setAttribute('position', new THREE.BufferAttribute(m.position, 3));
        if (m.normal) geo.setAttribute('normal', new THREE.BufferAttribute(m.normal, 3));
        geo.setIndex(new THREE.BufferAttribute(m.index, 1));
        if (!m.normal) geo.computeVertexNormals();
        const color = m.color ? new THREE.Color(m.color[0], m.color[1], m.color[2]) : null;
        g.add(new THREE.Mesh(geo, material(color)));
      }
      g.rotation.x = -Math.PI / 2;
      return { model: g, scale: 1 };
    }
    if (kind === 'stl') {
      const geo = new STLLoader().parse(buf);
      geo.computeVertexNormals();
      const g = new THREE.Group();
      g.add(new THREE.Mesh(geo, material()));
      g.rotation.x = -Math.PI / 2;
      return { model: g, scale: 1 };
    }
    if (kind === 'obj') {
      // `.obj` is also a compiler object file (MSVC, Keil, IAR): a Wavefront OBJ is text
      if (new Uint8Array(buf, 0, Math.min(buf.byteLength, 4096)).includes(0)) throw new Error(t('model3d.obj_binary'));
      const g = new OBJLoader().parse(new TextDecoder().decode(buf));
      g.traverse((o) => { if (o.isMesh) o.material = material(); });
      g.rotation.x = -Math.PI / 2;
      return { model: g, scale: 1 };
    }
    const gltf = await new GLTFLoader().parseAsync(buf, '');
    // glTF lengths are metres
    return { model: gltf.scene, scale: 1000 };
  }

  async function mount(three, kind, buf, isCancelled) {
    const { THREE, OrbitControls, RoomEnvironment } = three;
    const { model, scale } = await load(three, kind, buf);
    if (isCancelled()) return { setView() {}, dispose() {} };
    const bounds = new THREE.Box3().setFromObject(model);
    if (bounds.isEmpty() || !Number.isFinite(bounds.getSize(new THREE.Vector3()).length())) throw new Error(t('model3d.empty'));
    const renderer = new THREE.WebGLRenderer({ antialias: true });
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    renderer.toneMapping = THREE.NeutralToneMapping;
    host.replaceChildren(renderer.domElement);

    const scene = new THREE.Scene();
    scene.background = new THREE.Color('#e8ece9');
    const pmrem = new THREE.PMREMGenerator(renderer);
    const room = new RoomEnvironment();
    const env = pmrem.fromScene(room, 0.04).texture;
    room.dispose();
    scene.environment = env;
    scene.environmentIntensity = 0.55;
    scene.add(new THREE.HemisphereLight(0xffffff, 0x445550, 0.4));
    const sun = new THREE.DirectionalLight(0xffffff, 1.0);
    sun.position.set(1, 2, 1.5);
    scene.add(sun);

    const pivot = new THREE.Group();
    pivot.add(model);
    scene.add(pivot);
    pivot.updateMatrixWorld(true);
    const box = new THREE.Box3().setFromObject(pivot);
    const center = box.getCenter(new THREE.Vector3());
    // centre the model on the origin, which the camera orbits
    pivot.position.sub(center);
    const size = box.getSize(new THREE.Vector3());
    // the scene is Y-up: x, depth (z), height (y) → CAD x, y, z
    dims = [size.x, size.z, size.y].map((v) => v * scale);
    const radius = size.length() / 2;

    const camera = new THREE.PerspectiveCamera(35, 1, radius / 100, radius * 100);
    const controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.screenSpacePanning = true;

    const render = () => renderer.render(scene, camera);
    let frame = 0;
    const tick = () => { frame = 0; if (controls.update()) schedule(); render(); };
    const schedule = () => { if (!frame) frame = requestAnimationFrame(tick); };
    controls.addEventListener('change', schedule);

    let current = 'iso';
    let touched = false;
    controls.addEventListener('start', () => (touched = true));
    function setView(which) {
      current = which;
      touched = false;
      const tan = Math.tan((camera.fov * Math.PI) / 360);
      const dist = (radius / Math.min(tan, tan * camera.aspect)) * 1.1;
      const dir = {
        iso: [1, 0.8, 1.2],
        top: [0, 1, 0.0001],
        front: [0, 0, 1],
        right: [1, 0, 0],
      }[which];
      camera.position.set(...dir).normalize().multiplyScalar(dist);
      // OrbitControls keeps the up vector of its construction: always Y up
      controls.target.set(0, 0, 0);
      camera.lookAt(0, 0, 0);
      controls.update();
      schedule();
    }

    const resize = () => {
      const w = host.clientWidth, h = host.clientHeight;
      if (!w || !h) return;
      renderer.setSize(w, h, false);
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      if (touched) schedule();
      else setView(current);
    };
    const ro = new ResizeObserver(resize);
    ro.observe(host);
    resize();
    setView('iso');

    return {
      setView,
      dispose() {
        ro.disconnect();
        cancelAnimationFrame(frame);
        controls.dispose();
        model.traverse((o) => {
          o.geometry?.dispose();
          for (const m of [o.material].flat().filter(Boolean)) {
            for (const v of Object.values(m)) if (v?.isTexture) v.dispose();
            m.dispose();
          }
        });
        env.dispose();
        pmrem.dispose();
        // free the WebGL context too: browsers allow only a few at a time
        renderer.forceContextLoss();
        renderer.dispose();
        renderer.domElement.remove();
      },
    };
  }

  const mm = (v) => (v >= 100 ? v.toFixed(0) : v.toFixed(1));
</script>

<div class="row bar">
  <span class="grow muted small">
    {#if meshFile}{meshFile}{/if}
    {#if dims}· {t('model3d.size', { x: mm(dims[0]), y: mm(dims[1]), z: mm(dims[2]) })}{/if}
  </span>
  {#each ['iso', 'top', 'front', 'right'] as v}
    <button class="btn small" disabled={status !== 'ready'} onclick={() => view?.setView(v)}>{t(`model3d.${v}`)}</button>
  {/each}
</div>

<!-- the box is the hidden stage's containing block: it measures the column's width and
     stays inside it, instead of a viewport-wide box that widened the page -->
<div class="stagebox" class:pending={status !== 'ready'}>
  <div class="stage" bind:this={host} class:hidden={status !== 'ready'}></div>
  {#if status === 'loading'}
    <p class="empty">{t('model3d.loading')}</p>
  {:else if status === 'error'}
    <p class="empty">{error}</p>
  {/if}
</div>
{#if status === 'ready'}
  <p class="muted small">{t('model3d.hint')}</p>
{/if}

<style>
  .bar { margin-bottom: var(--s2); gap: var(--s2); }
  .stage { height: min(62vh, 600px); border: 1px solid var(--line-2); border-radius: var(--r-m); overflow: hidden; }
  .stage :global(canvas) { display: block; width: 100%; height: 100%; touch-action: none; }
  .stagebox { position: relative; min-width: 0; }
  /* while hidden the stage keeps its size for the renderer but must not stretch the page */
  .stagebox.pending { overflow: hidden; }
  .hidden { position: absolute; top: 0; left: 0; visibility: hidden; width: 100%; }
</style>
