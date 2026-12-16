import { html, useEffect, useState } from '../../vendor/preact-htm.js';
import { set, useStore } from '../store.js';
import { t } from '../i18n.js';
import { Button, Input, Notice, Select } from '../ui.js';
import { BusPreview } from '../preview.js';
import { call } from '../api.js';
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
  const [refresh, setRefresh] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [exportMessage, setExportMessage] = useState('');
  const c = s.choice;
  const bus = curBus();

  const acceptState = (next) => {
    setStudio(next);
    setProjectName(next?.project?.name || '');
    if (!next?.project?.layers?.some((layer) => layer.id === selected)) {
      setSelected(next?.project?.layers?.at(-1)?.id || '');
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
      const next = await call('livery_action', { action: name, data });
      acceptState(next);
      if (name === 'add_fill' || name === 'add_stripe') setSelected(next.project.layers.at(-1)?.id || '');
      setRefresh((value) => value + 1);
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setBusy(false);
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
        if (!next.export?.finished) timer = window.setTimeout(poll, 500);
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
  const layers = project?.layers || [];
  const layer = layers.find((item) => item.id === selected);
  const paintLayer = layer && ['zone', 'strook', 'tekst', 'vorm', 'pad', 'penseel'].includes(layer.soort);
  const save = async () => {
    setBusy(true);
    setError('');
    try {
      acceptState(await call('livery_save'));
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setBusy(false);
    }
  };
  const exportLivery = async () => {
    setBusy(true);
    setError('');
    setExportMessage('');
    try {
      acceptState(await call('livery_export'));
    } catch (reason) {
      setError(reason?.message || String(reason));
    } finally {
      setBusy(false);
    }
  };
  const setColour = (colour) => action('set_colour', { id: layer.id, colour });
  const rename = (name) => action('rename_project', { name });

  return html`<section class="livery-studio">
    <header class="studio-header">
      <${Button} icon="left" label="Back to Drive" title="Return to Drive with this bus selected" onClick=${() => set({ page: 'drive' })} />
      <div class="studio-title">
        <h1>${t('Livery Studio')}</h1>
        <span>${busLabel(bus)}${bus.manufacturer ? ` · ${bus.manufacturer}` : ''}</span>
      </div>
      <${Button} small icon="undo" title="Undo (Ctrl+Z)" disabled=${!studio?.canUndo || busy} onClick=${() => action('undo')} />
      <${Button} small icon="redo" title="Redo (Ctrl+Y)" disabled=${!studio?.canRedo || busy} onClick=${() => action('redo')} />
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
          <${Button} small label="+ Colour" title="Add colour fill layer" disabled=${!studio || busy} onClick=${() => action('add_fill', { colour: '#c83c35' })} />
          <${Button} small label="+ Stripe" title="Add stripe layer" disabled=${!studio || busy} onClick=${() => action('add_stripe', { colour: '#f4c542' })} />
        </div>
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
        <${BusPreview}
          class="studio-viewer"
          look=${look}
          realtime
          refresh=${refresh}
          onLiveryTargets=${setTargets}
          onReady=${loadState}
          onError=${setError}
        />
      </div>
      <aside class="studio-panel studio-properties">
        <div class="studio-panel-heading">
          <span class="studio-kicker">${t('Selected bus')}</span>
          <h2>${busLabel(bus)}</h2>
          <span class="muted small">${bus.manufacturer || t('Installed vehicle')}</span>
        </div>
        <label class="field">
          <span>${t('Starting livery')}</span>
          <${Select} raw value=${c.paint} options=${paints} onChange=${(paint) => choose({ paint })} />
        </label>
        <label class="field">
          <span>${t('Livery name')}</span>
          <${Input} value=${projectName} placeholder="Name shown in game" disabled=${!studio || busy} onInput=${setProjectName} onBlur=${() => {
            const name = projectName;
            if (name !== (project?.name || '')) rename(name);
          }} />
        </label>
        ${layer && html`<div class="studio-selected-layer">
          <div class="studio-selected-heading">
            <span class="studio-kicker">${t('Layer properties')}</span>
            <b>${layer.naam}</b>
          </div>
          ${paintLayer && html`<label class="studio-colour-field">
            <span>${t('Layer colour')}</span>
            <input type="color" value=${colourOf(layer)} disabled=${busy || layer.vergrendeld} onChange=${(event) => setColour(event.currentTarget.value)} />
          </label>`}
          <label class="studio-toggle">
            <input type="checkbox" checked=${!!layer.vergrendeld} disabled=${busy} onChange=${() => action('lock', { id: layer.id })} />
            <span>${t('Lock layer')}</span>
          </label>
          <${Button} small kind="danger" label="Delete layer" disabled=${busy || layer.vergrendeld} onClick=${() => action('delete', { id: layer.id })} />
        </div>`}
        <div class="studio-tip">
          <b>${t('Paint on the bus')}</b>
          <span>${t('The layer stack is rendered into the bus’s actual paint textures. Drag to orbit and scroll to zoom.')}</span>
        </div>
        ${targets.length > 0 && html`<div class="studio-targets">${t('{count} paint texture(s) connected', { count: targets.length })}</div>`}
        ${(studio?.export || exportMessage) && html`<div class="studio-export">
          <b>${t(exportMessage || studio?.export?.message || 'Exporting livery')}</b>
          ${studio?.export && html`<div class="progress"><div style=${`width:${Math.round(studio.export.progress * 100)}%`}></div></div>`}
          ${studio?.export?.error && html`<${Notice} kind="danger">${studio.export.error}</${Notice}>`}
        </div>`}
      </aside>
    </div>
  </section>`;
}
