import { Component, inject, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState } from '../state';

interface Settings {
  name: string | null; default_quota: number | null; lan_app_origins: string[] | null;
  defaults: { name: string; default_quota: number; lan_app_origins: string[] };
}

@Component({
  selector: 'rs-settings',
  imports: [FormsModule],
  template: `
@if (loaded(); as d) {
<form (ngSubmit)="save()" #form="ngForm">
<section class="panel padded"><h2>Household</h2>
  <label>Household name<input name="name" [(ngModel)]="name" maxlength="40" [placeholder]="d.defaults.name"><small>Shown in the manager’s title bar. Leave empty for “{{d.defaults.name}}”.</small></label>
  <label>Quota for new accounts (MiB)<input name="quota" type="number" min="0" step="any" [(ngModel)]="quotaMiB" [placeholder]="(d.defaults.default_quota / 1048576).toString()"><small>Leave empty for this server’s default ({{s.size(d.defaults.default_quota)}}). Existing accounts keep their quota.</small></label>
</section>
<section class="panel padded"><h2>Household apps without HTTPS</h2>
  <p>Small boards often serve their apps over plain <code>http://</code>. Apps from origins listed here may ask for storage access; the permission page warns that the connection is unencrypted, so anyone on the Wi-Fi could read what such an app reads or writes.</p>
  <label class="checkbox"><input type="radio" name="origins-mode" [value]="false" [(ngModel)]="customOrigins"> Use this server’s default: <code>{{ d.defaults.lan_app_origins.join(', ') || 'none' }}</code></label>
  <label class="checkbox"><input type="radio" name="origins-mode" [value]="true" [(ngModel)]="customOrigins"> Use my own list</label>
  @if (customOrigins) {<label>Allowed origins, one per line<textarea name="origins" rows="4" [(ngModel)]="originsText" spellcheck="false" placeholder="http://*.local"></textarea><small><code>http://*.local</code> allows any single-name <code>.local</code> host; <code>http://192.168.1.50:8080</code> allows exactly that origin. An empty list allows none. HTTPS apps never need to be listed.</small></label>}
</section>
<button class="primary" [disabled]="s.busy() || !form.valid">Save settings</button>
</form>
} @else {<p class="muted">Loading settings…</p>}`,
})
export class SettingsPage {
  s = inject(ManagerState);
  loaded = signal<Settings | null>(null);
  name = ''; quotaMiB: number | null = null; customOrigins = false; originsText = '';

  constructor() { this.load().catch(e => this.s.error.set(e instanceof Error ? e.message : 'Could not load settings.')); }

  async load() {
    const d = await this.s.api<Settings>(this.s.forTarget('settings'));
    this.name = d.name ?? '';
    this.quotaMiB = d.default_quota == null ? null : d.default_quota / 1048576;
    this.customOrigins = d.lan_app_origins != null;
    this.originsText = (d.lan_app_origins ?? d.defaults.lan_app_origins).join('\n');
    this.loaded.set(d);
  }

  save() {
    void this.s.perform(async () => {
      const quota = this.quotaMiB === null || (this.quotaMiB as unknown) === '' ? null : Math.round(Number(this.quotaMiB) * 1048576);
      await this.s.post(this.s.forTarget('settings'), {
        name: this.name.trim() || null,
        default_quota: quota,
        lan_app_origins: this.customOrigins ? this.originsText.split('\n').map(l => l.trim()).filter(Boolean) : null,
      });
      await this.load();
      this.s.name.set(this.name.trim() || this.loaded()!.defaults.name);
      this.s.notice.set('Settings saved.');
    });
  }
}
