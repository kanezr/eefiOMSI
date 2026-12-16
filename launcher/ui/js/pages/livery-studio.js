import { html } from '../../vendor/preact-htm.js';
import { set, useStore } from '../store.js';
import { t } from '../i18n.js';
import { Button, Input, Notice, Select } from '../ui.js';
import { BusPreview } from '../preview.js';
import { call } from '../api.js';
import { choose, curBus } from '../data.js';
import { useState } from '../vendor/preact-htm.js';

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

export function LiveryStudioPage() {
  const s = useStore();
  const [paintTargets, setPaintTargets] = useState([]);
  const [paintTarget, setPaintTarget] = useState('');
  const [fillEnabled, setFillEnabled] = useState(true);
  const [fillColor, setFillColor] = useState('#c83c35');
  const [stripeEnabled, setStripeEnabled] = useState(false);
  const [stripeColor, setStripeColor] = useState('#f4c542');
  const [stripeWidth, setStripeWidth] = useState('0.08');
  const [stripeSpacing, setStripeSpacing] = useState('0.25');
  const [stripeAngle, setStripeAngle] = useState('0');
  const [refresh, setRefresh] = useState(0);
  const [applying, setApplying] = useState(false);
  const [paintError, setPaintError] = useState('');
  const c = s.choice;
  const bus = curBus();
  if (!bus) {
    return html`<section class="livery-studio-empty">
      <${Button} icon="left" label="Back to Drive" onClick=${() => set({ page: 'drive' })} />
      <${Notice} kind="warn">Choose an installed bus on the Drive page to open its showroom.</${Notice}>
      <${Button} kind="primary" label="Choose a bus" onClick=${() => set({ page: 'drive' })} />
    </section>`;
  }

  const paints = [['', bus.default_paint ? `${t('Standard')} (${bus.default_paint})` : t('Standard')], ...bus.paints.map((paint) => [paint, paint])];
  const look = { bus: bus.file, paint: c.paint, map: c.map, weather: '', time: 12 * 60, date: c.date };
  const applyPaint = async () => {
    setApplying(true);
    setPaintError('');
    const rgb = (hex) => [1, 3, 5].map((at) => Number.parseInt(hex.slice(at, at + 2), 16));
    try {
      await call('preview_paint', {
        target: paintTarget,
        layers: {
          fill: fillEnabled ? rgb(fillColor) : null,
          stripe: stripeEnabled
            ? {
                color: rgb(stripeColor),
                width: Number(stripeWidth),
                spacing: Number(stripeSpacing),
                angle: Number(stripeAngle),
              }
            : null,
        },
      });
      setRefresh((value) => value + 1);
    } catch (error) {
      setPaintError(error?.message || String(error));
    } finally {
      setApplying(false);
    }
  };

  return html`<section class="livery-studio">
    <header class="studio-header">
      <${Button} icon="left" label="Back to Drive" title="Return to Drive with this bus selected" onClick=${() => set({ page: 'drive' })} />
      <div class="studio-title">
        <h1>${t('Livery Studio')}</h1>
        <span>${busLabel(bus)}${bus.manufacturer ? ` · ${bus.manufacturer}` : ''}</span>
      </div>
      <span class="tag accent">${t('Showroom')}</span>
    </header>
    <div class="studio-layout">
      <div class="studio-canvas">
        <${BusPreview}
          class="studio-viewer"
          look=${look}
          realtime
          refresh=${refresh}
          onPaintTargets=${(targets) => {
            setPaintTargets(targets);
            setPaintTarget((selected) => targets.some((target) => target.id === selected) ? selected : targets[0]?.id || '');
          }}
        />
      </div>
      <aside class="studio-panel">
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
          <span>${t('Paint surface')}</span>
          <${Select}
            raw
            value=${paintTarget}
            options=${paintTargets.map((target) => [target.id, target.label])}
            disabled=${paintTargets.length === 0}
            placeholder="No paintable surfaces"
            onChange=${setPaintTarget}
          />
        </label>
        <div class="studio-paint-controls">
          <label class="studio-toggle">
            <input type="checkbox" checked=${fillEnabled} onChange=${(event) => setFillEnabled(event.currentTarget.checked)} />
            <span>${t('Colour fill')}</span>
          </label>
          <label class="studio-colour-field">
            <span>${t('Fill colour')}</span>
            <input type="color" value=${fillColor} disabled=${!fillEnabled} onInput=${(event) => setFillColor(event.currentTarget.value)} />
          </label>
          <label class="studio-toggle">
            <input type="checkbox" checked=${stripeEnabled} onChange=${(event) => setStripeEnabled(event.currentTarget.checked)} />
            <span>${t('Stripe layer')}</span>
          </label>
          <label class="studio-colour-field">
            <span>${t('Stripe colour')}</span>
            <input type="color" value=${stripeColor} disabled=${!stripeEnabled} onInput=${(event) => setStripeColor(event.currentTarget.value)} />
          </label>
          ${stripeEnabled && html`<div class="studio-number-grid">
            <label class="field"><span>${t('Width (UV)')}</span><${Input} type="number" value=${stripeWidth} onInput=${setStripeWidth} min="0.005" max="0.45" step="0.01" /></label>
            <label class="field"><span>${t('Spacing (UV)')}</span><${Input} type="number" value=${stripeSpacing} onInput=${setStripeSpacing} min="0.02" max="1" step="0.01" /></label>
            <label class="field"><span>${t('Angle')}</span><${Input} type="number" value=${stripeAngle} onInput=${setStripeAngle} min="0" max="359" step="5" /></label>
          </div>`}
          <${Button} kind="primary" label=${applying ? 'Applying…' : 'Apply to bus'} disabled=${applying || !paintTarget} onClick=${applyPaint} />
          ${paintError && html`<${Notice} kind="warn">${paintError}</${Notice}>`}
          ${paintTargets.length === 0 && html`<${Notice}>${t('No paintable CTC surfaces were found for this bus.')}</${Notice}>`}
        </div>
        <div class="studio-tip">
          <b>${t('Inspect the bus')}</b>
          <span>${t('Drag to orbit and use the scroll wheel to zoom. The preview uses the game’s bus model and showroom renderer.')}</span>
        </div>
        <div class="studio-next">
          <span class="tag">${t('Live UV preview')}</span>
          <p>${t('Colour and stripe layers update the selected bus texture in the showroom. Saving and exporting liveries are planned for later milestones.')}</p>
        </div>
      </aside>
    </div>
  </section>`;
}
