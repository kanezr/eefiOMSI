import { html } from '../../vendor/preact-htm.js';
import { set, useStore } from '../store.js';
import { t } from '../i18n.js';
import { Button, Notice, Select } from '../ui.js';
import { BusPreview } from '../preview.js';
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

export function LiveryStudioPage() {
  const s = useStore();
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
        <${BusPreview} class="studio-viewer" look=${look} realtime />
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
        <div class="studio-tip">
          <b>${t('Inspect the bus')}</b>
          <span>${t('Drag to orbit and use the scroll wheel to zoom. The preview uses the game’s bus model and showroom renderer.')}</span>
        </div>
        <div class="studio-next">
          <span class="tag">${t('Showroom preview')}</span>
          <p>${t('Painting tools and editable livery layers are planned for the next milestone.')}</p>
        </div>
      </aside>
    </div>
  </section>`;
}
