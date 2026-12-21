import { Component, computed, inject, signal } from '@angular/core';
import { Grant, ManagerState } from '../state';

interface ModuleUse { module: string; level: string; documents: number; bytes: number; shared: string[] }
interface AppView { grant: Grant; modules: ModuleUse[]; writable: boolean; everything: boolean }

/** Modules a scope covers: `notes:rw` -> notes (and public/notes). */
function scopeModules(grant: Grant): { module: string; level: string }[] {
  return grant.scopes.map(s => { const [module, level] = s.split(':'); return { module, level }; });
}

@Component({
  selector: 'rs-apps',
  template: `
<section class="panel"><div class="panel-heading"><div><h2>Apps with access</h2><p>Revoking access stops an app from reading or changing this account’s data.</p></div></div>
@for (app of apps(); track app.grant.id) {
<article class="app-row app-card"><div class="app-main">
  <h3>{{ label(app.grant) }} @if (app.grant.developer) {<span class="role">developer token</span>}</h3>
  <div class="chips">@for (scope of app.grant.scopes; track scope) {<span>{{scope}}</span>}</div>
  <p class="muted">@if (app.grant.created) {Allowed {{ day(app.grant.created) }} · }expires {{ day(app.grant.expires) }}@if (app.grant.last_used) { · last used {{ moment(app.grant.last_used) }}} @else { · not used since the server started}</p>
  <details (toggle)="requestsOpened($event, app.grant.id)"><summary>Recent requests</summary>
  @if (requests()[app.grant.id]; as log) {@if (log.length) {<table class="mini"><tbody>@for (r of log; track $index) {<tr><td class="nowrap">{{ moment(r.at) }}</td><td><code class="inline">{{r.method}} {{r.path}}</code></td><td><span [class]="'check ' + (r.status < 300 ? 'ok' : r.status < 500 ? 'warn' : 'fail')">{{r.status}}</span></td></tr>}</tbody></table>} @else {<p class="muted">No requests since the server started.</p>}} @else {<p class="muted">Loading…</p>}
  </details>
  <table class="mini"><tbody>@for (m of app.modules; track m.module) {<tr><td><code class="inline">{{ m.module === '*' ? 'everything' : m.module + '/' }}</code> {{ m.level === 'rw' ? 'read & write' : 'read only' }}</td><td>{{m.documents}} documents · {{s.size(m.bytes)}}</td><td class="muted">@if (m.shared.length) {also used by {{ m.shared.join(', ') }}}</td></tr>}</tbody></table>
</div>
<div class="app-actions">
  @if (app.writable) {<button (click)="readOnly(app)" [disabled]="s.busy()">Make read-only</button>}
  <button (click)="revoke(app.grant.id)" [disabled]="s.busy()">Revoke access</button>
  @if (!app.everything) {<button class="danger-link" (click)="revokeAndDelete(app)" [disabled]="s.busy()">Revoke and delete its data</button>}
</div></article>
} @empty {<div class="empty"><h3>No connected apps</h3><p>Apps appear here after you approve their access request.</p></div>}
</section>`,
})
export class AppsPage {
  s = inject(ManagerState);

  // Apps are granted in other tabs: show the current list, not the one from sign-in.
  constructor() { void this.s.perform(() => this.s.refresh()); }

  apps = computed<AppView[]>(() => {
    const summary = this.s.summary(); if (!summary) return [];
    return summary.grants.map(grant => {
      const modules = scopeModules(grant).map(({ module, level }) => {
        const docs = summary.documents.filter(d => module === '*' || d.path.startsWith(`${module}/`) || d.path.startsWith(`public/${module}/`));
        const shared = summary.grants.filter(g => g.id !== grant.id && scopeModules(g).some(m => m.module === module || m.module === '*')).map(g => this.label(g));
        return { module, level, documents: docs.length, bytes: docs.reduce((n, d) => n + d.length, 0), shared };
      });
      return { grant, modules, writable: grant.scopes.some(s => s.endsWith(':rw')), everything: modules.some(m => m.module === '*') };
    });
  });

  day(seconds: number) { return new Date(seconds * 1000).toLocaleDateString(undefined, { dateStyle: 'medium' }); }
  moment(seconds: number) { return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' }); }
  requests = signal<Record<string, { at: number; method: string; path: string; status: number }[]>>({});
  requestsOpened(event: Event, id: string) {
    if (!(event.target as HTMLDetailsElement).open) return;
    this.s.api<{ requests: { at: number; method: string; path: string; status: number }[] }>(this.s.forTarget('requests', { id }))
      .then(r => this.requests.update(all => ({ ...all, [id]: r.requests })))
      .catch(e => this.s.error.set(e instanceof Error ? e.message : 'Could not load requests.'));
  }
  label(grant: Grant) { return grant.developer ? grant.client.replace(/^developer:\s*/, '') : grant.client; }

  revoke(id: string) {
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('revoke'), { id });
      await this.s.refresh(); this.s.notice.set('App access revoked.');
    });
  }
  readOnly(app: AppView) {
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('grant'), { id: app.grant.id, scopes: app.grant.scopes.map(s => s.replace(/:rw$/, ':r')) });
      await this.s.refresh(); this.s.notice.set(`${this.label(app.grant)} can now only read.`);
    });
  }
  revokeAndDelete(app: AppView) {
    const modules = app.modules.map(m => m.module);
    const shared = app.modules.filter(m => m.shared.length);
    const warning = shared.length ? `\n\nOther apps also use ${shared.map(m => m.module).join(', ')}: they lose this data too.` : '';
    if (!confirm(`Revoke ${this.label(app.grant)} and delete everything in ${modules.map(m => m + '/').join(', ')} (including public copies)? Deleted documents stay restorable from history for a while.${warning}`)) return;
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('revoke'), { id: app.grant.id });
      for (const module of modules) await this.s.api(this.s.forTarget('module', { module }), { method: 'DELETE' });
      await this.s.refresh(); this.s.notice.set('App access revoked and its data deleted.');
    });
  }
}
