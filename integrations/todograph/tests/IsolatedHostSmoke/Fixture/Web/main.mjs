import { LitElement } from 'lit';
import { PluginWidget, html, nothing, uiButton } from 'todograph:ui/sdk.mjs';

const pluginId = 'ainbox-consumer-smoke-fixture';
const validId = id => Number.isSafeInteger(id) && id > 0;
const validReadTime = time => Number.isSafeInteger(time) && time >= 0;
const mayMark = item => item.readAtMillis === null && item.state === 'active' && item.canMarkRead === true;

class FixtureInbox extends LitElement {
  static styles = PluginWidget.styles;
  static properties = {
    items: { state: true }, loading: { state: true }, loadError: { state: true },
    pending: { state: true }, uncertain: { state: true },
  };

  #context;
  #session;

  set context(value) { this.#context = value; this.#sync(); }
  get context() { return this.#context; }
  connectedCallback() { super.connectedCallback(); this.#sync(); }
  disconnectedCallback() { this.#session?.abort.abort(); this.#session = undefined; super.disconnectedCallback(); }

  #sync() {
    const id = this.context?.projectId;
    const project = this.isConnected && this.context?.active !== false && typeof id === 'string' &&
      /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(id) ? id : undefined;
    if (project === this.#session?.project) return;
    this.#session?.abort.abort();
    this.#session = undefined;
    this.items = [];
    this.pending = null;
    this.uncertain = null;
    this.loadError = false;
    this.loading = !!project;
    if (!project) return;
    const session = this.#session = {
      project, abort: new AbortController(),
      url: `/api/plugins/${pluginId}/projects/${encodeURIComponent(project)}/fixture-inbox`,
    };
    void this.#load(session);
  }

  async #load(session) {
    try {
      const { items } = await this.#request(session, '', 'GET');
      if (!Array.isArray(items) || !items.every(item => validId(item?.id) && typeof item.title === 'string' &&
          typeof item.message === 'string' && (item.readAtMillis === null || validReadTime(item.readAtMillis)))) {
        throw new Error('Invalid inbox reply');
      }
      if (this.#session === session) this.items = items;
    } catch {
      if (this.#session === session) this.loadError = true;
    } finally {
      if (this.#session === session) this.loading = false;
    }
  }

  async #request(session, path, method) {
    const response = await fetch(session.url + path, {
      method, signal: session.abort.signal, credentials: 'omit', redirect: 'error', cache: 'no-store',
    });
    if (!response.ok) throw new Error('Fixture request failed');
    return response.json();
  }

  async #mark(item) {
    const session = this.#session;
    if (!session || this.pending != null || this.uncertain != null || !this.items.includes(item) || !mayMark(item)) return;
    this.pending = item.id;
    try {
      const receipt = await this.#request(session, `/${item.id}/read`, 'PUT');
      if (receipt?.id !== item.id || !validReadTime(receipt.readAtMillis)) throw new Error('Invalid receipt');
      if (this.#session === session) {
        this.items = this.items.map(entry => entry === item ? { ...entry, readAtMillis: receipt.readAtMillis } : entry);
      }
    } catch {
      if (this.#session === session) this.uncertain = item.id;
    } finally {
      if (this.#session === session) this.pending = null;
    }
  }

  render() {
    return html`<section aria-labelledby="inbox-title">
      <h1 id="inbox-title">Входящие AInbox</h1>
      ${this.loading ? html`<p role="status">Загрузка входящих…</p>` : nothing}
      ${this.loadError ? html`<tg-alert tone="error" heading="Не удалось загрузить входящие"
        message="Обновите страницу для повторной проверки."></tg-alert>` : nothing}
      ${this.uncertain != null ? html`<tg-alert tone="error" heading="Отметка не подтверждена"
        message="Обновите страницу, чтобы проверить состояние сообщения."></tg-alert>` : nothing}
      ${this.items?.map(item => html`<article>
        <h2 data-title></h2><p data-message></p>
        <p role="status">${item.readAtMillis === null ? 'Не прочитано' : 'Прочитано'}</p>
        ${mayMark(item) ? uiButton({ label: 'Отметить прочитанным', busy: this.pending === item.id,
          busyLabel: 'Отмечаем прочитанным…', disabled: this.uncertain != null || (this.pending != null && this.pending !== item.id),
          onClick: () => void this.#mark(item) }) : nothing}
      </article>`) ?? nothing}
      ${this.items?.length === 0 && this.#session && !this.loading && !this.loadError ? html`<p>Нет входящих сообщений.</p>` : nothing}
    </section>`;
  }

  updated() {
    this.renderRoot.querySelectorAll('article').forEach((row, i) => {
      row.querySelector('[data-title]').textContent = this.items[i].title;
      row.querySelector('[data-message]').textContent = this.items[i].message;
    });
  }
}

customElements.define('ainbox-smoke-inbox', FixtureInbox);
