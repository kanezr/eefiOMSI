import { html, useEffect, useRef, useState } from '../../vendor/preact-htm.js';
import { set, useStore } from '../store.js';
import { t } from '../i18n.js';
import { Button, Input, Notice, Select, useConfirm } from '../ui.js';
import { BusPreview } from '../preview.js';
import { call, onPhone } from '../api.js';
import { choose, curBus } from '../data.js';

export function PaintThisBus({ small = false }) {
  useStore();
  const bus = curBus();
  if (!bus) return null;
  return html`<${Button} small=${small} icon="bus" label=${small ? undefined : 'Paint this bus'} title="Paint this bus" onClick=${() => set({ page: 'livery-studio' })} />`;
}

function busLabel(bus) {
  if (!bus.manufacturer || !bus.name.toLowerCase().startsWith(bus.manufacturer.toLowerCase())) return bus.name;
  return bus.name.slice(bus.manufacturer.length).replace(/^[\s\-–|:,/]+/, '') || bus.name;
}

function sampleSurfacePoints(points, limit) {
  if (points.length <= limit) return points;
  const stride = (points.length - 1) / (limit - 1);
  return Array.from({ length: limit }, (_, index) => points[Math.round(index * stride)]);
}

const colourOf = (layer) => /^#[0-9a-f]{6}$/i.test(layer?.kleur || '') ? layer.kleur : '#c83c35';
const kindOf = (layer) => ({
  zone: 'Colour fill',
  strook: 'Stripe',
  tekst: 'Text',
  afbeelding: 'Image',
  vorm: 'Shape',
  pad: 'Pen path',
  penseel: 'Brush',
}[layer?.soort] || 'Layer');

export function LiveryStudioPage() {
  const s = useStore();
  const [targets, setTargets] = useState([]);
  const [studio, setStudio] = useState(null);
  const [selected, setSelected] = useState('');
  const [projectName, setProjectName] = useState('');
  const [tool, setTool] = useState('select');
  const [guidesVisible, setGuidesVisible] = useState(true);
  const [snapEnabled, setSnapEnabled] = useState(false);
  const [snapToleranceCm, setSnapToleranceCm] = useState(12);
  const [lightingPreset, setLightingPreset] = useState('studio');
  const [penPoints, setPenPoints] = useState([]);
  const [side, setSide] = useState('L');
  const [fillColor, setFillColor] = useState('#c83c35');
  const [stripeColor, setStripeColor] = useState('#f4c542');
  const [stripeTemplate, setStripeTemplate] = useState('onderband');
  const [textDraft, setTextDraft] = useState('Your text');
  const [shapeChoice, setShapeChoice] = useState('rechthoek');
  const [brushRadius, setBrushRadius] = useState(8);
  const imageInput = useRef();
  const penFinishing = useRef(false);
  const [refresh, setRefresh] = useState(0);
  const [liveDraft, setLiveDraft] = useState(null);
  const [transformInput, setTransformInput] = useState(null);
  const liveInFlight = useRef(Promise.resolve());
  const liveRunning = useRef(false);
  const liveFinishing = useRef(false);
  const livePending = useRef(null);
  const liveFrame = useRef(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [exportMessage, setExportMessage] = useState('');
  const [confirm, confirmDialog] = useConfirm();
  const c = s.choice;
  const bus = curBus();

  const acceptState = (next) => {
    setStudio(next);
    setProjectName(next?.project?.naam || '');
    if (!next?.project?.lagen?.some((layer) => layer.id === selected)) {
      setSelected(next?.project?.lagen?.at(-1)?.id || '');
    }
  };
  const loadState = async () => {
    try {
      acceptState(await call('livery_state'));
      setError('');
    } catch (reason) {
      setError(reason?.message || String(reason));
    }
  };
  const action = async (name, data = {}) => {
    setBusy(true);
    setError('');
    try {
      await settleLivePreview();
      const next = await call('livery_action', { action: name, data });
      acceptState(next);
      if (['add_fill', 'add_stripe', 'add_text', 'add_shape', 'add_brush', 'add_image', 'pen_path'].includes(name)) setSelected(next.project.lagen?.at(-1)?.id || '');
      setRefresh((value) => value + 1);
      return next;
    } catch (reason) {
      setError(reason?.message || String(reason));
      return null;
    } finally {
      setBusy(false);
    }
  };
  const changeLighting = async (preset) => {
    const previous = lightingPreset;
    setLightingPreset(preset);
    if (!await action('studio_lighting', { preset })) setLightingPreset(previous);
  };

  const sendLivePreview = () => {
    liveFrame.current = 0;
    if (liveRunning.current || liveFinishing.current || !livePending.current) return;
    const update = livePending.current;
    livePending.current = null;
    liveRunning.current = true;
    liveInFlight.current = liveInFlight.current.then(async () => {
      await call('livery_action', { action: 'preview_layer', data: update });
      setRefresh((value) => value + 1);
    })
      .catch((reason) => setError(reason?.message || String(reason)))
      .finally(() => {
        liveRunning.current = false;
        if (livePending.current && !liveFinishing.current && !liveFrame.current) liveFrame.current = requestAnimationFrame(sendLivePreview);
      });
  };
  const queueLivePreview = (id, property, values) => {
    setLiveDraft((previous) => ({
      ...(previous?.id === id ? previous : {}),
      id,
      ...(property === 'transform' ? { transform: values } : values),
    }));
    livePending.current = { id, property, ...values };
    if (liveFrame.current || liveRunning.current || liveFinishing.current) return;
    liveFrame.current = requestAnimationFrame(sendLivePreview);
  };
  const finishLivePreview = (id, property, values) => {
    setLiveDraft((previous) => ({
      ...(previous?.id === id ? previous : {}),
      id,
      ...(property === 'transform' ? { transform: values } : values),
    }));
    if (liveFrame.current) cancelAnimationFrame(liveFrame.current);
    liveFrame.current = 0;
    livePending.current = null;
    liveFinishing.current = true;
    const request = liveInFlight.current.then(async () => {
      await call('livery_action', { action: 'preview_layer', data: { id, property, ...values } });
      const next = await call('livery_action', { action: 'commit_preview' });
      acceptState(next);
      setRefresh((value) => value + 1);
      if (!livePending.current) setLiveDraft(null);
      setError('');
      return next;
    });
    const settled = request
      .catch((reason) => {
        setError(reason?.message || String(reason));
        return null;
      })
      .finally(() => {
        liveFinishing.current = false;
        if (livePending.current && !liveFrame.current) liveFrame.current = requestAnimationFrame(sendLivePreview);
      });
    liveInFlight.current = settled;
    return settled;
  };
  const settleLivePreview = async () => {
    if (livePending.current) {
      const { id, property, ...values } = livePending.current;
      finishLivePreview(id, property, values);
    }
    await liveInFlight.current;
    if (liveDraft) {
      acceptState(await call('livery_action', { action: 'commit_preview' }));
      setLiveDraft(null);
    }
  };

  useEffect(() => {
    const handler = (event) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key !== 'z' && key !== 'y') return;
      event.preventDefault();
      action(key === 'z' && !event.shiftKey ? 'undo' : 'redo');
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  });

  const exporting = !!studio?.export && !studio.export.finished;
  useEffect(() => {
    if (!exporting) return undefined;
    let active = true;
    const poll = async () => {
      try {
        const next = await call('livery_export_poll');
        if (!active) return;
        acceptState(next);
        setExportMessage(next.export?.error || next.export?.message || '');
        if (!next.export?.finished) {
          timer = window.setTimeout(poll, 500);
        } else if (!next.export.error) {
          try {
            const vehicles = await call('vehicles');
            set({ vehicles });
          } catch (reason) {
            if (active) setError(reason?.message || String(reason));
          }
        }
      } catch (reason) {
        if (active) {
          setError(reason?.message || String(reason));
          timer = window.setTimeout(poll, 1000);
        }
      }
    };
    let timer = window.setTimeout(poll, 500);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [exporting]);

  if (!bus) {
    return html`<section class="livery-studio-empty">
      <${Button} icon="left" label="Back to Drive" onClick=${() => set({ page: 'drive' })} />
      <${Notice} kind="warn">Choose an installed bus on the Drive page to open its showroom.</${Notice}>
      <${Button} kind="primary" label="Choose a bus" onClick=${() => set({ page: 'drive' })} />
    </section>`;
  }

  const paints = [['', bus.default_paint ? `${t('Standard')} (${bus.default_paint})` : t('Standard')], ...bus.paints.map((paint) => [paint, paint])];
  const look = { bus: bus.file, paint: c.paint, map: c.map, weather: '', time: 12 * 60, date: c.date, studio: true };
  const project = studio?.project;
  const layers = project?.lagen || [];
  const layer = layers.find((item) => item.id === selected);
  const layerDraft = liveDraft?.id === layer?.id ? liveDraft : null;
  const opacity = layerDraft?.opacity ?? layer?.dekking ?? 1;
  const layerColour = layerDraft?.colour ?? colourOf(layer);
  const paintLayer = layer && ['zone', 'strook', 'tekst', 'vorm', 'pad', 'penseel'].includes(layer.soort);
  const place = layer?.plaats;
  const centre = place?.midden || [0, 0, 0];
  const baseTransform = place && {
    side: place.zijde || 'L',
    x: Number(centre[0] || 0),
    y: Number(centre[2] || 0),
    z: Number(centre[1] || 0),
    width: Number(place.breedteM || 1),
    height: Number(place.hoogteM || place.breedteM || 1),
    rotation: Number(place.draai || 0),
  };
  const transform = baseTransform && { ...baseTransform, ...(layerDraft?.transform || {}) };
  const save = async () => {
    setBusy(true);
    setError('');
    try {
      await settleLivePreview();
      acceptState(await call('livery_save'));
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setBusy(false);
    }
  };
  const exportLivery = async () => {
    if (project?.geplaatst && !await confirm({
      title: 'Replace exported livery?',
      text: `This project is already exported as "${project.geplaatst.naam}". Export again to replace that livery with the current design?`,
      yes: 'Replace livery',
    })) return;
    setBusy(true);
    setError('');
    setExportMessage('');
    try {
      await settleLivePreview();
      acceptState(await call('livery_export'));
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setBusy(false);
    }
  };
  const updateTransform = (key, raw) => {
    if (!layer || !transform) return;
    const values = { ...(transformInput?.id === layer.id ? transformInput.values : {}), [key]: raw };
    setTransformInput({ id: layer.id, values });
    if (!raw.trim() || !Number.isFinite(Number(raw))) return;
    queueLivePreview(layer.id, 'transform', { ...transform, [key]: Number(raw) });
  };
  const finishTransform = (key, raw) => {
    if (!layer || !transform) return;
    if (!raw.trim() || !Number.isFinite(Number(raw))) {
      const previous = liveDraft?.id === layer.id ? liveDraft.transform : null;
      setTransformInput(null);
      if (previous) {
        finishLivePreview(layer.id, 'transform', previous).then(() => setError('Enter a valid number for the surface transform.'));
      } else {
        setError('Enter a valid number for the surface transform.');
      }
      return;
    }
    setTransformInput(null);
    finishLivePreview(layer.id, 'transform', { ...transform, [key]: Number(raw) });
  };
  const rename = (name) => action('rename_project', { name });
  const activateTool = async (nextTool) => {
    const finishedPen = tool === 'pen' && nextTool !== 'pen' && penPoints.length >= 3;
    if (finishedPen && !await finishPen()) return;
    if (nextTool === 'brush' && (finishedPen || layer?.soort !== 'penseel')) {
      const next = await action('add_brush', { colour: fillColor });
      if (!next) return;
    }
    setTool(nextTool);
    if (nextTool !== 'pen') setPenPoints([]);
  };
  const addText = () => action('add_text', { text: textDraft, colour: fillColor, side });
  const addShape = () => action('add_shape', { shape: shapeChoice, colour: fillColor, side });
  const addImage = async () => {
    if (onPhone) {
      imageInput.current?.click();
      return;
    }
    try {
      const path = await call('pick_file', { title: 'Choose a livery image' });
      if (path) await action('add_image', { path, side });
    } catch (reason) {
      setError(reason?.message || String(reason));
    }
  };
  const imageFromPhone = (event) => {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (!file) return;
    if (file.size > 20 * 1024 * 1024) {
      setError('Images must be 20 MB or smaller.');
      return;
    }
    const reader = new FileReader();
    reader.onerror = () => setError('Could not read the selected image.');
    reader.onload = () => {
      const payload = String(reader.result || '').split(',', 2)[1];
      if (!payload) {
        setError('The selected image could not be read.');
        return;
      }
      action('add_image', { name: file.name, base64: payload, side });
    };
    reader.readAsDataURL(file);
  };
  const finishPen = async () => {
    if (penFinishing.current) return null;
    if (penPoints.length < 3) {
      setError('Draw at least three points on the bus to finish a pen path.');
      return null;
    }
    penFinishing.current = true;
    try {
      const next = await finishLivePreview('pen-preview', 'pen_path', {
        screenPoints: penPoints.map(({ x, y }) => ({ x, y })),
        aspect: penPoints[0].aspect,
        colour: fillColor,
      });
      if (next) {
        setSelected(next.project.lagen?.at(-1)?.id || '');
        setPenPoints([]);
      }
      return next;
    } finally {
      penFinishing.current = false;
    }
  };
  const paintStroke = (points, aspect, finish = false) => {
    if (layer?.soort !== 'penseel') {
      setError('Add or select a brush layer before painting.');
      return;
    }
    const values = {
      id: layer.id,
      screenPoints: sampleSurfacePoints(points, finish ? 512 : 192).map(({ x, y }) => ({ x, y })),
      aspect,
      radiusCm: Number(brushRadius),
      hardness: 0.6,
      opacity: 1,
    };
    if (finish) finishLivePreview(layer.id, 'brush_stroke', values);
    else queueLivePreview(layer.id, 'brush_stroke', values);
  };
  const moveOnBus = (point, finish = false) => {
    if (!layer?.plaats) {
      setError('Select a text, image, shape, or pen layer to move it on the bus.');
      return;
    }
    const values = {
      screenPoints: [{ x: point.x, y: point.y }],
      aspect: point.aspect,
      snap: snapEnabled,
      snapTolerance: Math.max(1, Math.min(50, Number(snapToleranceCm) || 12)) / 100,
    };
    if (finish) finishLivePreview(layer.id, 'move_surface', values);
    else queueLivePreview(layer.id, 'move_surface', values);
  };
  const addPenPoint = (point) => {
    if (penPoints.length >= 2048) {
      setError('Pen paths can contain at most 2048 points.');
      return;
    }
    const points = [...penPoints, point];
    setPenPoints(points);
    queueLivePreview('pen-preview', 'pen_path', {
      screenPoints: points.map(({ x, y }) => ({ x, y })),
      aspect: point.aspect,
      colour: fillColor,
    });
  };
  const openInGame = async () => {
    setBusy(true);
    setError('');
    try {
      const vehicles = await call('vehicles');
      set({ vehicles });
      choose({ paint: project.naam });
      set({ page: 'drive' });
    } catch (reason) {
      setError(reason?.message || String(reason));
      setBusy(false);
    }
  };

  useEffect(() => {
    setTextDraft(layer?.tekst ?? 'Your text');
  }, [selected, layer?.tekst]);
  useEffect(() => {
    setLiveDraft(null);
    setTransformInput(null);
  }, [selected]);

  return html`<section class="livery-studio">
    <header class="studio-header">
      <${Button} icon="left" label="Back to Drive" title="Return to Drive with this bus selected" onClick=${() => set({ page: 'drive' })} />
      <div class="studio-title">
        <h1>${t('Livery Studio')}</h1>
        <span>${busLabel(bus)}${bus.manufacturer ? ` · ${bus.manufacturer}` : ''}</span>
      </div>
      <${Button} small icon="history" title="Undo (Ctrl+Z)" disabled=${!studio?.canUndo || busy} onClick=${() => action('undo')} />
      <${Button} small icon="refresh" title="Redo (Ctrl+Y)" disabled=${!studio?.canRedo || busy} onClick=${() => action('redo')} />
      <${Button} small label="Save" disabled=${!studio || busy} onClick=${save} />
      <${Button} kind="primary" small label=${exporting ? 'Exporting…' : 'Export livery'} disabled=${!studio || busy || exporting} onClick=${exportLivery} />
    </header>
    <div class="studio-layout">
      <aside class="studio-panel studio-layers">
        <div class="studio-panel-heading">
          <span class="studio-kicker">${t('Layers')}</span>
          <h2>${t('Design stack')}</h2>
        </div>
        <div class="studio-layer-actions">
          <${Button} small label="+ Colour" title="Add colour fill layer" disabled=${!studio || busy} onClick=${() => action('add_fill', { colour: fillColor })} />
          <${Button} small label="+ Stripe" title="Add stripe layer" disabled=${!studio || busy} onClick=${() => action('add_stripe', { colour: stripeColor, template: stripeTemplate })} />
          <${Button} small label="+ Text" title="Add text on the bus" disabled=${!studio || busy} onClick=${addText} />
          <${Button} small label="+ Shape" title="Add a vector shape" disabled=${!studio || busy} onClick=${addShape} />
          <${Button} small label="+ Image" title="Import an image decal" disabled=${!studio || busy} onClick=${addImage} />
          <${Button} small label="+ Brush" title="Add a freehand brush layer" disabled=${!studio || busy} onClick=${() => action('add_brush', { colour: fillColor })} />
        </div>
        <input ref=${imageInput} type="file" accept=".png,.jpg,.jpeg,.bmp,.tga,.dds,.svg,image/*" hidden onChange=${imageFromPhone} />
        <label class="studio-colour-field">
          <span>${t('Fill colour')}</span>
          <input type="color" value=${fillColor} onChange=${(event) => setFillColor(event.currentTarget.value)} />
        </label>
        <label class="studio-colour-field">
          <span>${t('Stripe colour')}</span>
          <input type="color" value=${stripeColor} onChange=${(event) => setStripeColor(event.currentTarget.value)} />
        </label>
        <label class="field">
          <span>${t('Stripe preset')}</span>
          <${Select} raw value=${stripeTemplate} options=${[['onderband', 'Skirt band'], ['raamband', 'Window band'], ['dakband', 'Roof band'], ['schuin', 'Slanted'], ['golf', 'Wave'], ['tweekleurig', 'Two-tone'], ['frontvlak', 'Front face'], ['achtervlak', 'Rear face']]} onChange=${setStripeTemplate} />
        </label>
        <label class="field">
          <span>${t('Default decal side')}</span>
          <${Select} raw value=${side} options=${[['L', 'Left'], ['R', 'Right'], ['V', 'Front'], ['A', 'Rear'], ['D', 'Roof']]} onChange=${setSide} />
        </label>
        <div class="studio-layer-list">
          ${layers.map((item, index) => html`<div class=${'studio-layer' + (item.id === selected ? ' on' : '')} onClick=${() => setSelected(item.id)}>
            <button type="button" class="studio-layer-name" title=${item.naam} onClick=${() => setSelected(item.id)}>
              <span class="studio-layer-dot" style=${item.kleur ? `background:${colourOf(item)}` : ''}></span>
              <span><b>${item.naam}</b><small>${t(kindOf(item))}</small></span>
            </button>
            <button type="button" class="studio-layer-visibility" title=${item.zichtbaar ? 'Hide layer' : 'Show layer'} aria-label=${item.zichtbaar ? 'Hide layer' : 'Show layer'} onClick=${(event) => { event.stopPropagation(); action('toggle', { id: item.id }); }}>
              ${item.zichtbaar ? '◉' : '○'}
            </button>
            <div class="studio-layer-order">
              <button type="button" title="Move layer up" disabled=${index === 0 || busy} onClick=${(event) => { event.stopPropagation(); action('reorder', { id: item.id, to: index - 1 }); }}>↑</button>
              <button type="button" title="Move layer down" disabled=${index === layers.length - 1 || busy} onClick=${(event) => { event.stopPropagation(); action('reorder', { id: item.id, to: index + 1 }); }}>↓</button>
            </div>
          </div>`)}
          ${!layers.length && html`<p class="studio-empty-hint">${t('Add a colour or stripe layer to begin painting.')}</p>`}
        </div>
        ${studio?.recovered && html`<${Notice}>${t('Recovered an unsaved project.')}</${Notice}>`}
        ${error && html`<${Notice} kind="danger">${error}</${Notice}>`}
      </aside>
      <div class="studio-canvas">
        <div class="studio-toolbar">
          <${Button} small kind=${tool === 'select' ? 'primary' : ''} label="Orbit" title="Orbit the showroom camera" onClick=${() => activateTool('select')} />
          <${Button} small kind=${tool === 'move' ? 'primary' : ''} label="Move" title="Drag the selected decal to another bus surface" disabled=${!layer?.plaats} onClick=${() => activateTool('move')} />
          <${Button} small kind=${tool === 'brush' ? 'primary' : ''} label="Brush" title="Paint freehand on the bus" onClick=${() => activateTool('brush')} />
          <${Button} small kind=${tool === 'pen' ? 'primary' : ''} label="Pen" title="Click points on the bus to draw a vector path" onClick=${() => activateTool('pen')} />
          ${tool === 'brush' && html`<label class="studio-brush-size">${t('Brush cm')}<input type="number" min="1" max="100" value=${brushRadius} onInput=${(event) => setBrushRadius(event.currentTarget.value)} /></label>`}
          ${tool === 'pen' && html`<${Button} small label=${`Finish path (${penPoints.length})`} disabled=${busy || penPoints.length < 3} onClick=${finishPen} />`}
          <${Button} small kind=${guidesVisible ? 'primary' : ''} label="Guides" title="Show or hide bus panel and alignment guides" onClick=${() => setGuidesVisible((visible) => !visible)} />
          <${Button} small kind=${snapEnabled ? 'primary' : ''} label="Snap" title="Snap decal movement to bus guides" onClick=${() => setSnapEnabled((enabled) => !enabled)} />
          ${snapEnabled && html`<label class="studio-snap-tolerance" title="Distance from a guide before a decal snaps">
            ${t('Snap cm')}<input type="number" min="1" max="50" step="1" value=${snapToleranceCm} onInput=${(event) => setSnapToleranceCm(event.currentTarget.value)} />
          </label>`}
          <label class="studio-lighting">
            <span>${t('Lighting')}</span>
            <${Select} raw value=${lightingPreset} disabled=${busy} options=${[['studio', 'Studio'], ['daylight', 'Daylight'], ['night', 'Night / street']]} onChange=${changeLighting} />
          </label>
        </div>
        <${BusPreview}
          class="studio-viewer"
          look=${look}
          realtime
          refresh=${refresh}
          paintTool=${tool}
          showGuides=${guidesVisible}
          onLightingPreset=${setLightingPreset}
          onLiveryTargets=${setTargets}
          onReady=${loadState}
          onError=${setError}
          onSurfaceStroke=${paintStroke}
          onSurfacePoint=${addPenPoint}
          onSurfaceMove=${moveOnBus}
        />
        ${tool === 'pen' && html`<div class="studio-draw-hint">${t('Click three or more points on the bus, then finish the path.')}</div>`}
      </div>
      <aside class="studio-panel studio-properties">
        <div class="studio-panel-heading">
          <span class="studio-kicker">${t('Selected bus')}</span>
          <h2>${busLabel(bus)}</h2>
          <span class="muted small">${bus.manufacturer || t('Installed vehicle')}</span>
        </div>
        <label class="field">
          <span>${t('Starting livery / exported livery')}</span>
          <${Select} raw value=${c.paint} options=${paints} onChange=${(paint) => choose({ paint })} />
          <small class="muted">${t('Choose one of your exported liveries to reopen its editable project.')}</small>
        </label>
        <label class="field">
          <span>${t('Livery name')}</span>
          <${Input} value=${projectName} placeholder="Name shown in game" disabled=${!studio || busy} onInput=${setProjectName} onBlur=${() => {
            const name = projectName;
            if (name !== (project?.naam || '')) rename(name);
          }} />
        </label>
        ${layer && html`<div class="studio-selected-layer">
          <div class="studio-selected-heading">
            <span class="studio-kicker">${t('Layer properties')}</span>
            <${Input} value=${layer.naam} onInput=${() => {}} onBlur=${(event) => {
              const name = event.currentTarget.value.trim();
              if (name && name !== layer.naam) action('rename_layer', { id: layer.id, name });
            }} />
          </div>
          ${paintLayer && html`<label class="studio-colour-field">
            <span>${t('Layer colour')}</span>
            <input type="color" value=${layerColour} disabled=${busy || layer.vergrendeld} onInput=${(event) => queueLivePreview(layer.id, 'colour', { colour: event.currentTarget.value })} onChange=${(event) => finishLivePreview(layer.id, 'colour', { colour: event.currentTarget.value })} />
          </label>`}
          <label class="field">
            <span>${t('Opacity')}</span>
            <input class="studio-opacity" type="range" min="0" max="1" step="0.01" value=${opacity} disabled=${busy || layer.vergrendeld} onInput=${(event) => queueLivePreview(layer.id, 'opacity', { opacity: Number(event.currentTarget.value) })} onChange=${(event) => finishLivePreview(layer.id, 'opacity', { opacity: Number(event.currentTarget.value) })} />
          </label>
          ${layer.soort === 'tekst' && html`<div class="studio-type-controls">
            <label class="field"><span>${t('Text')}</span><${Input} maxLength=${256} value=${textDraft} onInput=${(value) => {
              const text = value.slice(0, 256);
              setTextDraft(text);
              queueLivePreview(layer.id, 'text', { text });
            }} onBlur=${() => textDraft !== layer.tekst && finishLivePreview(layer.id, 'text', { text: textDraft })} /></label>
            <label class="field"><span>${t('Font')}</span><${Select} raw value=${layer.lettertype || 'Hanken Grotesk'} options=${(studio?.fonts || []).map((font) => [font, font])} onChange=${(font) => action('set_font', { id: layer.id, font })} /></label>
          </div>`}
          ${layer.soort === 'vorm' && html`<label class="field">
            <span>${t('Shape')}</span>
            <${Select} raw value=${layer.vorm} options=${studio?.shapes || []} onChange=${(shape) => action('set_shape', { id: layer.id, shape })} />
          </label>`}
          ${layer.soort === 'afbeelding' && html`<label class="studio-toggle">
            <input type="checkbox" checked=${!!layer.witDoorzichtig} disabled=${busy || layer.vergrendeld} onChange=${(event) => action('image_white_clear', { id: layer.id, enabled: event.currentTarget.checked })} />
            <span>${t('Make white transparent')}</span>
          </label>`}
          ${layer.soort === 'strook' && html`<label class="field">
            <span>${t('Stripe template')}</span>
            <${Select} raw value=${layer.sjabloon} options=${[['onderband', 'Skirt band'], ['raamband', 'Window band'], ['dakband', 'Roof band'], ['schuin', 'Slanted'], ['golf', 'Wave'], ['tweekleurig', 'Two-tone'], ['frontvlak', 'Front face'], ['achtervlak', 'Rear face']]} onChange=${(template) => action('set_stripe_template', { id: layer.id, template })} />
          </label>`}
          ${place && html`<div class="studio-transform">
            <span class="studio-kicker">${t('Surface transform')}</span>
            <label class="field"><span>${t('Bus side')}</span><${Select} raw value=${transform.side} options=${[['L', 'Left'], ['R', 'Right'], ['V', 'Front'], ['A', 'Rear'], ['D', 'Roof']]} onChange=${(nextSide) => action('transform', { id: layer.id, ...transform, side: nextSide })} /></label>
            <div class="studio-transform-grid">
              ${[['x', 'X (m)'], ['y', 'Forward (m)'], ['z', 'Height (m)'], ['width', 'Width (m)'], ['height', 'Height (m)'], ['rotation', 'Rotation (°)']].map(([key, label]) => html`<label class="field">
                <span>${t(label)}</span>
                <${Input} type="number" step=${key === 'rotation' ? 1 : 0.05} value=${transformInput?.id === layer.id ? transformInput.values[key] ?? transform[key] : transform[key]} onInput=${(value) => updateTransform(key, value)} onBlur=${(event) => finishTransform(key, event.currentTarget.value)} disabled=${busy || layer.vergrendeld} />
              </label>`)}
            </div>
          </div>`}
          <label class="studio-toggle">
            <input type="checkbox" checked=${!!layer.vergrendeld} disabled=${busy} onChange=${() => action('lock', { id: layer.id })} />
            <span>${t('Lock layer')}</span>
          </label>
          <${Button} small kind="danger" label="Delete layer" disabled=${busy || layer.vergrendeld} onClick=${() => action('delete', { id: layer.id })} />
        </div>`}
        <label class="studio-toggle">
          <input type="checkbox" checked=${project?.spiegel?.aan !== false} disabled=${!studio || busy} onChange=${(event) => action('set_mirror', { enabled: event.currentTarget.checked })} />
          <span>${t('Mirror decals to the other side')}</span>
        </label>
        ${tool === 'pen' && html`<p class="studio-empty-hint">${t('The pen traces a closed vector shape through your points.')}</p>`}
        <div class="studio-tip">
          <b>${t('Paint on the bus')}</b>
          <span>${t('Move mode drags decals across the bus. Orbit mode turns the showroom; scroll to zoom.')}</span>
        </div>
        ${targets.length > 0 && html`<div class="studio-targets">${t('{count} paint texture(s) connected', { count: targets.length })}</div>`}
        ${(studio?.export || exportMessage) && html`<div class="studio-export">
          <b>${t(exportMessage || studio?.export?.message || 'Exporting livery')}</b>
          ${studio?.export && html`<div class="progress"><div style=${`width:${Math.round(studio.export.progress * 100)}%`}></div></div>`}
          ${studio?.export?.error && html`<${Notice} kind="danger">${studio.export.error}</${Notice}>`}
          ${studio?.export?.finished && !studio.export.error && html`<${Button} small kind="primary" label="Open in game" onClick=${openInGame} disabled=${busy} />`}
        </div>`}
      </aside>
    </div>
    ${confirmDialog}
  </section>`;
}
