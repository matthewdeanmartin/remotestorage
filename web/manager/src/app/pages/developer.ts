import { Component, computed, inject, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState } from '../state';
import { DeveloperFacts, brief, starterApp } from '../kit';

interface Sent { status: number; headers: [string, string][]; body: string; folder: string[] | null; ms: number }

@Component({
  selector: 'rs-developer',
  imports: [FormsModule],
  template: `
@if (facts(); as f) {
<section class="panel padded"><h2>Connection facts</h2>
<p class="muted">What any remoteStorage app needs to reach {{f.account}}’s storage. The brief below includes all of it.</p>
<dl class="facts">
  <div><dt>User address</dt><dd><code>{{f.address}}</code></dd></div>
  <div><dt>Storage root</dt><dd><code>{{f.storage_root}}</code></dd></div>
  <div><dt>Consent page</dt><dd><code>{{f.authorize}}</code></dd></div>
  <div><dt>Plain-HTTP apps allowed from</dt><dd><code>{{ f.lan_app_origins.join(', ') || 'nowhere (HTTPS only)' }}</code></dd></div>
</dl></section>

<section class="panel padded"><h2>Starter kit</h2>
<p>Pick a module (the top-level folder your app owns) and a name. You get a single-file app that already connects, lists, adds, edits and deletes, with conflicts handled, plus a brief that tells an LLM, or you, everything about this server.</p>
<div class="two-col"><label>Module<input name="module" [(ngModel)]="module" pattern="[a-z0-9]{1,32}" required><small>Lowercase letters and digits, e.g. <code>chores</code>.</small></label>
<label>App name<input name="title" [(ngModel)]="title" maxlength="60" required></label></div>
<div class="button-row"><button class="primary" (click)="download('index.html', app(), 'text/html')" [disabled]="!valid()">Download app (index.html)</button><button (click)="download('BRIEF.md', text(), 'text/markdown')" [disabled]="!valid()">Download LLM brief (BRIEF.md)</button><button (click)="copy(text())" [disabled]="!valid()">Copy brief</button></div>
<label>Brief preview<textarea aria-label="Brief preview" rows="10" readonly [value]="text()"></textarea></label>
</section>

<section class="panel padded"><h2>Developer tokens</h2>
<p>A token for testing (curl, firmware, a new app) without the consent page. It works only for your own storage and only within its scope, and it shows up in Connected apps like any app.</p>
@if (self()) {
<form (ngSubmit)="createToken()" #tokenForm="ngForm"><div class="two-col">
<label>Label<input name="label" [(ngModel)]="label" maxlength="40" required placeholder="chores firmware"></label>
<label>Scope<input name="scope" [(ngModel)]="scope" required placeholder="chores:rw"><small><code>module:r</code> or <code>module:rw</code>; several separated by spaces.</small></label></div>
<label>Expires after<select name="days" [(ngModel)]="days"><option [ngValue]="1">1 day</option><option [ngValue]="7">7 days</option><option [ngValue]="30">30 days</option></select></label>
<button class="primary" [disabled]="s.busy() || !tokenForm.valid">Create token</button></form>
@if (token()) {<div class="message" role="status" aria-label="New token"><p><strong>Copy this token now; it is not shown again.</strong></p><code>{{token()}}</code><p class="muted">curl -H "Authorization: Bearer {{token()}}" {{f.storage_root}}/{{scope.split(':')[0]}}/</p></div>}
} @else {<p class="muted">Tokens are personal: sign in as {{s.target()}} to create one.</p>}
</section>

<section class="panel padded"><h2>API explorer</h2>
<p>Send requests to the storage API as an app would. Use a developer token; folders end in <code>/</code>.</p>
<label>Token<input name="explore-token" type="password" [(ngModel)]="exploreToken" autocomplete="off"></label>
<div class="explorer-line"><select aria-label="Method" name="method" [(ngModel)]="method"><option>GET</option><option>HEAD</option><option>PUT</option><option>DELETE</option></select>
<span class="prefix">/storage/{{f.account}}/</span><input aria-label="Path" name="path" [(ngModel)]="path" placeholder="chores/items/"></div>
<div class="two-col"><label>If-Match<input name="if-match" [(ngModel)]="ifMatch" placeholder='"etag"'></label><label>If-None-Match<input name="if-none-match" [(ngModel)]="ifNoneMatch" placeholder="* or &quot;etag&quot;"></label></div>
@if (method === 'PUT') {<label>Content-Type<input name="ctype" [(ngModel)]="contentType"></label><label>Body<textarea name="body" rows="5" [(ngModel)]="body" spellcheck="false"></textarea></label>}
<button class="primary" (click)="send(f)" [disabled]="sending() || !exploreToken">Send</button>
@if (sent(); as r) {
  <div class="response" aria-label="Response"><p><span [class]="'check ' + (r.status < 300 ? 'ok' : r.status < 500 ? 'warn' : 'fail')">{{r.status}}</span> in {{r.ms}} ms</p>
  <dl class="facts">@for (h of r.headers; track h[0]) {<div><dt>{{h[0]}}</dt><dd>{{h[1]}}</dd></div>}</dl>
  @if (r.folder) {<p>Folder items:</p><ul class="folder">@for (name of r.folder; track name) {<li><button class="file-link" (click)="openItem(name, f)">{{name}}</button></li>} @empty {<li class="muted">(empty)</li>}</ul>}
  @if (r.body) {<textarea aria-label="Response body" rows="8" readonly [value]="r.body"></textarea>}</div>
}
</section>
} @else {<p class="muted">Loading…</p>}`,
})
export class DeveloperPage {
  s = inject(ManagerState);
  facts = signal<DeveloperFacts | null>(null);
  module = 'chores'; title = 'Household chores';
  label = ''; scope = 'chores:rw'; days = 1; token = signal('');
  exploreToken = ''; method = 'GET'; path = ''; ifMatch = ''; ifNoneMatch = ''; contentType = 'application/json'; body = '{}';
  sending = signal(false); sent = signal<Sent | null>(null);
  self = computed(() => this.s.target() === this.s.me()?.username);

  constructor() {
    this.s.api<DeveloperFacts>(this.s.forTarget('developer')).then(f => this.facts.set(f))
      .catch(e => this.s.error.set(e instanceof Error ? e.message : 'Could not load developer facts.'));
  }

  valid() { return /^[a-z0-9]{1,32}$/.test(this.module) && this.title.trim().length > 0; }
  app() { return starterApp(this.facts()!, this.module, this.title.trim()); }
  text() { return this.valid() ? brief(this.facts()!, this.module, this.title.trim()) : ''; }
  download(name: string, content: string, type: string) {
    const url = URL.createObjectURL(new Blob([content], { type: `${type}; charset=utf-8` }));
    const a = document.createElement('a'); a.href = url; a.download = name; a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
  copy(content: string) { void navigator.clipboard.writeText(content).then(() => this.s.notice.set('Brief copied.')); }

  createToken() {
    void this.s.perform(async () => {
      const r = await this.s.post<{ token: string }>(this.s.forTarget('tokens'), { label: this.label, scope: this.scope, days: this.days });
      this.token.set(r.token); this.exploreToken = r.token;
      await this.s.refresh();
    });
  }

  openItem(name: string, f: DeveloperFacts) {
    const base = this.path.endsWith('/') || this.path === '' ? this.path : this.path.slice(0, this.path.lastIndexOf('/') + 1);
    this.path = base + name; this.method = 'GET'; this.ifMatch = ''; this.ifNoneMatch = '';
    void this.send(f);
  }

  async send(f: DeveloperFacts) {
    this.sending.set(true);
    const started = performance.now();
    try {
      const headers: Record<string, string> = { Authorization: `Bearer ${this.exploreToken}` };
      if (this.ifMatch) headers['If-Match'] = this.ifMatch;
      if (this.ifNoneMatch) headers['If-None-Match'] = this.ifNoneMatch;
      const init: RequestInit = { method: this.method, headers };
      if (this.method === 'PUT') { headers['Content-Type'] = this.contentType; init.body = this.body; }
      const path = this.path.split('/').map(p => encodeURIComponent(decodeURIComponent(p))).join('/');
      const response = await fetch(`${f.storage_root}/${path}`, init);
      const text = this.method === 'HEAD' ? '' : await response.text();
      const shown = ['etag', 'content-type', 'content-length', 'last-modified', 'cache-control', 'www-authenticate'];
      const headersOut: [string, string][] = shown.flatMap(h => (response.headers.get(h) ? [[h, response.headers.get(h)!] as [string, string]] : []));
      let folder: string[] | null = null; let body = text;
      if (text && (response.headers.get('content-type') || '').includes('json')) {
        try {
          const json = JSON.parse(text); body = JSON.stringify(json, null, 2);
          if (this.path === '' || this.path.endsWith('/')) folder = Object.keys(json.items ?? {});
        } catch { /* not JSON after all */ }
      }
      if (response.headers.get('etag') && this.method === 'GET') this.ifMatch = response.headers.get('etag')!;
      this.sent.set({ status: response.status, headers: headersOut, body, folder, ms: Math.round(performance.now() - started) });
    } catch (e) {
      this.sent.set({ status: 0, headers: [], body: `Network error: ${e instanceof Error ? e.message : e}`, folder: null, ms: Math.round(performance.now() - started) });
    } finally { this.sending.set(false); }
  }
}
