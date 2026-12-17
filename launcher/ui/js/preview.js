// The bus preview: drawn by the game's own renderer (the launcher's helper, `openomsi
// --launcher-service`), with the game's own showroom - the bus with its
// textures and every part, under the chosen time and weather.
//
// One request a picture, and the drag and the wheel ride along with it, so a turn costs one
// round trip. Nothing is asked while nothing moves or the window is hidden; moving
// pictures are capped at 30 per second to leave room for the launcher's interface. The
// dedicated studio can opt into a 60 fps, lower-resolution interaction mode.

import { html, useEffect, useRef, useState } from '../vendor/preact-htm.js';
import { call, on } from './api.js';
import { t } from './i18n.js';
import { Icon } from './icons.js';
import { Spinner } from './ui.js';

async function frame(args) {
  const buf = new Uint8Array(await call('preview_frame', args));
  const n = new DataView(buf.buffer, buf.byteOffset).getUint32(0, true);
  const head = JSON.parse(new TextDecoder().decode(buf.subarray(4, 4 + n)));
  const jpeg = buf.length > 4 + n ? new Blob([buf.subarray(4 + n)], { type: 'image/jpeg' }) : null;
  return { head, jpeg };
}

const VIEWS = [['outside', 'Outside view', 'bus'], ['passenger', 'Passenger view', 'users'], ['driver', "Driver's view", 'person']];

export function BusPreview({ look, class: cls = '', realtime = false, onLiveryTargets, onReady, onError, onLightingPreset, showGuides = false, paintTool = 'select', onSurfaceStroke, onSurfacePoint, onSurfaceMove, refresh = 0 }) {
  const host = useRef();
  const canvas = useRef();
  const guideCanvas = useRef();
  const currentGuides = useRef([]);
  const currentLightingPreset = useRef('');
  const showGuidesRef = useRef(showGuides);
  showGuidesRef.current = showGuides;
  const [state, setState] = useState('loading');
  // what the loop sends next: the drag and zoom gathered since the last picture
  const r = useRef({ alive: true, force: true, dx: 0, dy: 0, zoom: 1, view: null, dragging: false, easing: false, painting: false, wake: null });
  const [views, setViews] = useState('outside|');
  const liveryTargets = useRef('');
  const studioReady = useRef(false);
  const previewError = useRef('');
  const surfacePoints = useRef(null);
  const callbacks = useRef({});
  callbacks.current = { onLiveryTargets, onReady, onError, onLightingPreset, onSurfaceStroke, onSurfacePoint, onSurfaceMove };

  const drawGuides = () => {
    const element = guideCanvas.current;
    const bounds = host.current;
    if (!element || !bounds) return;
    const ratio = window.devicePixelRatio || 1;
    const width = bounds.clientWidth;
    const height = bounds.clientHeight;
    const pixelWidth = Math.round(width * ratio);
    const pixelHeight = Math.round(height * ratio);
    if (element.width !== pixelWidth || element.height !== pixelHeight) {
      element.width = pixelWidth;
      element.height = pixelHeight;
    }
    const context = element.getContext('2d');
    if (!context) return;
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, height);
    if (!showGuidesRef.current) return;
    context.lineWidth = 1.25;
    context.lineCap = 'round';
    for (const guide of currentGuides.current) {
      const points = guide?.points;
      if (!Array.isArray(points) || points.length !== 2 || points.some((point) => !Array.isArray(point) || point.length !== 2 || !point.every(Number.isFinite))) continue;
      context.strokeStyle = guide.name === 'center' ? 'rgba(255, 205, 112, .82)' : 'rgba(115, 210, 246, .78)';
      context.setLineDash(guide.name === 'windows' ? [6, 4] : [3, 5]);
      context.beginPath();
      context.moveTo(points[0][0] * width, points[0][1] * height);
      context.lineTo(points[1][0] * width, points[1][1] * height);
      context.stroke();
    }
    context.setLineDash([]);
  };

  const wake = (force) => {
    const st = r.current;
    if (force) st.force = true;
    const w = st.wake;
    st.wake = null;
    w?.();
  };

  useEffect(() => {
    const st = r.current;
    st.alive = true;
    let lastFrame = 0;
    const interval = 1000 / (realtime ? 60 : 30);
    const paced = () => new Promise((res) => {
      const step = (t) => (t - lastFrame >= interval - 2 ? res() : requestAnimationFrame(step));
      if (performance.now() - lastFrame >= interval) res();
      else requestAnimationFrame(step);
    });
    (async () => {
      while (st.alive) {
        if (document.hidden) {
          await new Promise((res) => (st.wake = res));
          continue;
        }
        await paced();
        if (!st.alive) break;
        lastFrame = performance.now();
        const el = host.current;
        const width = el?.clientWidth || 640;
        const height = el?.clientHeight || 360;
        const dpr = window.devicePixelRatio || 1;
        const soft = st.dragging || st.easing || st.painting;
        const studioInteraction = look?.studio && soft;
        const k = realtime
          ? studioInteraction
            ? Math.min(1, 800 / width, 500 / height)
            : Math.min(2048 / width, 2048 / height)
          : Math.min(dpr, 2);
        const w = Math.max(64, Math.round(width * k));
        const h = Math.max(64, Math.round(height * k));
        const quality = realtime ? (studioInteraction ? 50 : 85) : (soft ? 70 : 90);
        const args = { w, h, force: st.force, dx: st.dx, dy: st.dy, zoom: st.zoom, quality, view: st.view };
        st.view = null;
        st.dx = st.dy = 0;
        st.zoom = 1;
        st.force = false;
        let more = false;
        try {
          const { head, jpeg } = await frame(args);
          if (!st.alive) break;
          currentGuides.current = head.guides || [];
          drawGuides();
          if (head.lightingPreset && currentLightingPreset.current !== head.lightingPreset) {
            currentLightingPreset.current = head.lightingPreset;
            callbacks.current.onLightingPreset?.(head.lightingPreset);
          }
          if (head.error && previewError.current !== head.error) {
            previewError.current = head.error;
            callbacks.current.onError?.(head.error);
          } else if (!head.error) {
            previewError.current = '';
          }
          const nextLiveryTargets = JSON.stringify(head.liveryTargets || []);
          if (liveryTargets.current !== nextLiveryTargets) {
            liveryTargets.current = nextLiveryTargets;
            callbacks.current.onLiveryTargets?.(head.liveryTargets || []);
          }
          if (look?.studio && head.picture && !head.busy && !studioReady.current) {
            studioReady.current = true;
            callbacks.current.onReady?.();
          }
          if (jpeg && canvas.current) {
            const bmp = await createImageBitmap(jpeg);
            try {
              if (!st.alive) break;
              const c = canvas.current;
              if (c) {
                if (c.width !== bmp.width || c.height !== bmp.height) Object.assign(c, { width: bmp.width, height: bmp.height });
                c.getContext('2d').drawImage(bmp, 0, 0);
              }
            } finally {
              bmp.close();
            }
          }
          if (!st.alive) break;
          const nextViews = `${head.view || 'outside'}|${(head.views || []).join(',')}`;
          setViews((old) => old === nextViews ? old : nextViews);
          const nextState = head.failed || head.ok === false ? 'failed' : head.picture ? (head.busy ? 'switching' : 'ok') : 'loading';
          setState((old) => old === nextState ? old : nextState);
          st.easing = !!head.moving;
          st.painting = !!head.painting;
          more = head.ok !== false && !head.failed && (head.busy || head.moving || head.painting || !head.picture);
          if (!more && soft && !st.dragging) st.force = true;
        } catch {
          setState('failed');
        }
        if (!st.alive) break;
        if (more || st.force || st.view || st.dx !== 0 || st.dy !== 0 || st.zoom !== 1) await new Promise((res) => requestAnimationFrame(res));
        else await new Promise((res) => (st.wake = res));
      }
    })();
    const ro = new ResizeObserver(() => {
      if (host.current?.clientWidth) {
        drawGuides();
        wake(true);
      }
    });
    ro.observe(host.current);
    const off = on('games-ended', () => wake(true));
    const visible = () => { if (!document.hidden) wake(true); };
    document.addEventListener('visibilitychange', visible);
    return () => {
      st.alive = false;
      wake();
      ro.disconnect();
      off();
      document.removeEventListener('visibilitychange', visible);
    };
  }, []);

  // another bus, paint, time or weather
  const key = JSON.stringify(look);
  useEffect(() => {
    if (!look?.bus) return;
    studioReady.current = false;
    liveryTargets.current = '';
    currentGuides.current = [];
    currentLightingPreset.current = '';
    drawGuides();
    call('preview_look', look).then(() => wake(true));
  }, [key]);

  useEffect(() => {
    wake(true);
  }, [refresh]);

  useEffect(() => {
    drawGuides();
  }, [showGuides]);

  const last = useRef(null);
  const [now, can] = views.split('|');
  const available = can ? can.split(',') : [];
  const surfacePoint = (event) => {
    const rect = event.currentTarget.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width)),
      y: Math.max(0, Math.min(1, (event.clientY - rect.top) / rect.height)),
      aspect: rect.width / rect.height,
    };
  };
  const pick = (view) => {
    r.current.view = view;
    wake(true);
  };
  return html`<div class=${'viewer ' + cls} ref=${host}
      onPointerDown=${(e) => {
        if (paintTool === 'pen') {
          callbacks.current.onSurfacePoint?.(surfacePoint(e));
          return;
        }
        if (paintTool === 'brush' || paintTool === 'move') {
          const point = surfacePoint(e);
          surfacePoints.current = { points: [point], aspect: point.aspect };
          r.current.dragging = true;
          e.currentTarget.setPointerCapture(e.pointerId);
          if (paintTool === 'brush') callbacks.current.onSurfaceStroke?.(surfacePoints.current.points, point.aspect, false);
          else callbacks.current.onSurfaceMove?.(point, false);
          return;
        }
        last.current = { x: e.clientX, y: e.clientY };
        r.current.dragging = true;
        e.currentTarget.setPointerCapture(e.pointerId);
      }}
      onPointerMove=${(e) => {
        if (surfacePoints.current) {
          const point = surfacePoint(e);
          const points = surfacePoints.current.points;
          const previous = points[points.length - 1];
          if (points.length < 2048 && Math.hypot((point.x - previous.x) * e.currentTarget.clientWidth, (point.y - previous.y) * e.currentTarget.clientHeight) >= 3) {
            points.push(point);
            if (paintTool === 'brush') callbacks.current.onSurfaceStroke?.(points, surfacePoints.current.aspect, false);
            else callbacks.current.onSurfaceMove?.(point, false);
          }
          return;
        }
        const p = last.current;
        if (!p) return;
        r.current.dx += e.clientX - p.x;
        r.current.dy += e.clientY - p.y;
        last.current = { x: e.clientX, y: e.clientY };
        wake();
      }}
      onPointerUp=${(e) => {
        if (surfacePoints.current) {
          const stroke = surfacePoints.current;
          surfacePoints.current = null;
          const point = surfacePoint(e);
          if (paintTool === 'brush') {
            if (stroke.points.length < 2048) stroke.points.push(point);
            callbacks.current.onSurfaceStroke?.(stroke.points, stroke.aspect, true);
          } else if (paintTool === 'move') {
            callbacks.current.onSurfaceMove?.(point, true);
          }
          r.current.dragging = false;
          wake(true);
          return;
        }
        last.current = null;
        r.current.dragging = false;
        wake(true);
      }}
      onPointerCancel=${(e) => {
        if (surfacePoints.current) {
          const stroke = surfacePoints.current;
          if (paintTool === 'brush') callbacks.current.onSurfaceStroke?.(stroke.points, stroke.aspect, true);
          else if (paintTool === 'move') callbacks.current.onSurfaceMove?.(stroke.points[stroke.points.length - 1], true);
        }
        surfacePoints.current = null;
        last.current = null;
        r.current.dragging = false;
        wake(true);
      }}
      onWheel=${(e) => {
        e.preventDefault();
        r.current.zoom *= e.deltaY > 0 ? 1.08 : 1 / 1.08;
        wake();
      }}>
    <canvas ref=${canvas} style=${{ visibility: state === 'failed' || state === 'loading' ? 'hidden' : 'visible' }}></canvas>
    <canvas class="preview-guides" ref=${guideCanvas} aria-hidden="true"></canvas>
    ${state === 'loading' && html`<div class="state"><${Spinner} /> ${t('Preparing the preview…')}</div>`}
    ${state === 'switching' && html`<div class="state corner"><${Spinner} /></div>`}
    ${state === 'failed' && html`<div class="state"><${Icon} name="bus" size=${28} /> ${t('No preview of this bus')}</div>`}
    ${state === 'ok' && html`<div class="hint">${t('Drag to turn, scroll to zoom')}</div>`}
    ${state !== 'failed' && available.length > 1 && html`<div class="preview-views" onPointerDown=${(e) => e.stopPropagation()} onWheel=${(e) => e.stopPropagation()}>
      ${VIEWS.map(([id, label, icon]) => html`<button type="button" class=${id === now ? 'on' : ''} aria-pressed=${id === now} disabled=${!available.includes(id)} title=${t(label)} onClick=${() => pick(id)}>
        <${Icon} name=${icon} size=${16} /><span>${t(label)}</span>
      </button>`)}
    </div>`}
  </div>`;
}
