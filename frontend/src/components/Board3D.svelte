<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // 3D view of the project's board: the server exports it with kicad-cli as GLB,
  // three.js shows it (loaded only when this tab is opened).
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';

  let { path } = $props();

  let host = $state();
  let status = $state('idle'); // idle | loading | ready | error
  let error = $state('');
  let missing = $state([]);
  let board = $state('');
  let view = null; // { setView, dispose }

  $effect(() => {
    const p = path;
    if (!p || !host) return;
    let cancelled = false;
    status = 'loading';
    error = '';
    (async () => {
      try {
        const [res, three] = await Promise.all([api.raw(`/board3d${qs({ path: p })}`), loadThree()]);
        const buf = await res.arrayBuffer();
        if (cancelled) return;
        missing = (res.headers.get('X-ElageR-Missing-Models') || '').split(',').filter(Boolean);
        board = decodeURIComponent(res.headers.get('X-ElageR-Board') || '');
        view = await mount(three, buf);
        if (cancelled) { view.dispose(); view = null; return; }
        status = 'ready';
      } catch (e) {
        if (!cancelled) { status = 'error'; error = e.message; }
      }
    })();
    return () => { cancelled = true; view?.dispose(); view = null; };
  });

  async function loadThree() {
    const [THREE, { GLTFLoader }, { OrbitControls }, { RoomEnvironment }] = await Promise.all([
      import('three'),
      import('three/addons/loaders/GLTFLoader.js'),
      import('three/addons/controls/OrbitControls.js'),
      import('three/addons/environments/RoomEnvironment.js'),
    ]);
    return { THREE, GLTFLoader, OrbitControls, RoomEnvironment };
  }

  async function mount({ THREE, GLTFLoader, OrbitControls, RoomEnvironment }, buf) {
    const gltf = await new GLTFLoader().parseAsync(buf, '');
    const renderer = new THREE.WebGLRenderer({ antialias: true });
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    renderer.toneMapping = THREE.NeutralToneMapping;
    host.replaceChildren(renderer.domElement);

    const scene = new THREE.Scene();
    scene.background = new THREE.Color('#e8ece9');
    const pmrem = new THREE.PMREMGenerator(renderer);
    const env = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
    scene.environment = env;
    scene.environmentIntensity = 0.55;
    scene.add(new THREE.HemisphereLight(0xffffff, 0x445550, 0.4));
    const sun = new THREE.DirectionalLight(0xffffff, 1.0);
    sun.position.set(1, 2, 1.5);
    scene.add(sun);

    // KiCad exports in metres with Y up; centre the board on the origin
    const model = gltf.scene;
    const box = new THREE.Box3().setFromObject(model);
    const center = box.getCenter(new THREE.Vector3());
    model.position.sub(center);
    scene.add(model);
    const size = box.getSize(new THREE.Vector3());
    const radius = Math.max(size.x, size.z) * 0.5;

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
      // fit the board (x by z) into the viewport, a little margin around it
      const tan = Math.tan((camera.fov * Math.PI) / 360);
      const fit = Math.max(size.z / 2 / tan, size.x / 2 / (tan * camera.aspect));
      const dist = fit * (which === 'iso' ? 1.25 : 1.1);
      const dir = {
        top: [0, 1, 0.0001],
        bottom: [0, -1, 0.0001],
        iso: [0.6, 0.9, 0.9],
      }[which];
      camera.position.set(...dir).normalize().multiplyScalar(dist);
      // KiCad's y axis (export: +Z) points down the screen; from below the board is mirrored
      // left-right, as in KiCad's flipped view
      if (which === 'iso') camera.up.set(0, 1, 0);
      else camera.up.set(0, 0, -1);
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
      // until the user moves the board, keep it fitted to the (resized) viewport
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
          for (const m of [o.material].flat().filter(Boolean)) m.dispose();
        });
        env.dispose();
        pmrem.dispose();
        renderer.dispose();
        renderer.domElement.remove();
      },
    };
  }
</script>

<div class="row bar">
  <h2 class="grow">{t('board3d.title')} {#if board}<span class="muted small">{board}</span>{/if}</h2>
  <button class="btn small" disabled={status !== 'ready'} onclick={() => view?.setView('top')}>{t('board3d.top')}</button>
  <button class="btn small" disabled={status !== 'ready'} onclick={() => view?.setView('bottom')}>{t('board3d.bottom')}</button>
  <button class="btn small" disabled={status !== 'ready'} onclick={() => view?.setView('iso')}>{t('board3d.iso')}</button>
</div>

<!-- the box is the hidden stage's containing block: it measures the column's width and
     stays inside it, instead of a viewport-wide box that widened the page -->
<div class="stagebox" class:pending={status !== 'ready'}>
  <div class="stage" bind:this={host} class:hidden={status !== 'ready'}></div>
  {#if status === 'loading'}
    <p class="empty">{t('board3d.loading')}</p>
  {:else if status === 'error'}
    <p class="empty">{error}</p>
  {/if}
</div>
{#if status === 'ready'}
  <p class="muted small">
    {t('board3d.hint')}
    {#if missing.length}<br />{t('board3d.missing', { refs: missing.join(', ') })}{/if}
  </p>
{/if}

<style>
  .bar { margin-bottom: var(--s2); }
  .stage { height: min(70vh, 640px); border: 1px solid var(--line-2); border-radius: var(--r-m); overflow: hidden; }
  .stage :global(canvas) { display: block; width: 100%; height: 100%; touch-action: none; }
  .stagebox { position: relative; min-width: 0; }
  /* while hidden the stage keeps its size for the renderer but must not stretch the page */
  .stagebox.pending { overflow: hidden; }
  .hidden { position: absolute; top: 0; left: 0; visibility: hidden; width: 100%; }
</style>
