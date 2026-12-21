import { Component, inject, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { LaunchApp, ManagerState } from '../state';

@Component({
  selector: 'rs-launcher',
  imports: [FormsModule],
  template: `
<section class="panel"><div class="panel-heading"><div><h2>Your app dashboard</h2><p>Open an app with <strong>{{s.launchers()?.account}}</strong>. The app asks you to confirm and approve access.</p></div><button class="primary" (click)="editApp()" [disabled]="s.busy()">+ Add app</button></div>
<div class="launcher-grid">
@for(app of [s.launchers()?.demo, s.launchers()?.author];track app?.name){@if(app){<article class="launch-card"><span class="launch-icon">{{app.name==='Notes sync demo' ? 'N' : 'W'}}</span><span class="eyebrow">HOUSEHOLD MINI APP</span><h3>{{app.name}}</h3><p>{{app.name==='Notes sync demo' ? 'Write a note here, pick it up in another browser.' : 'Edit one HTML page, save it to storage, and publish it.'}}</p><a class="launch-open" [href]="app.launch_url" target="_blank" rel="noopener noreferrer">Open {{app.name}} ↗</a></article>}}
@for(app of s.launchers()?.apps || [];track app.id){<article class="launch-card"><span class="launch-icon">{{app.name.slice(0,1).toUpperCase()}}</span><h3>{{app.name}}</h3><p class="app-url">{{app.url}}</p><a class="launch-open" [href]="app.launch_url" target="_blank" rel="noopener noreferrer">Open {{app.name}} ↗</a><div class="shortcut-actions"><button (click)="editApp(app)" [disabled]="s.busy()">Edit shortcut</button><button (click)="removeApp(app)" [disabled]="s.busy()">Remove shortcut</button></div></article>}
</div><p class="launcher-note">Saved shortcuts do not grant storage access. Manage permissions separately in Connected apps. Third-party apps must support remoteStorage launching.</p></section>
@if(editing()){<section class="panel padded"><div class="panel-heading"><h2>{{appId ? 'Edit app shortcut' : 'Add an app shortcut'}}</h2><button (click)="editing.set(false)">Cancel</button></div><form (ngSubmit)="saveApp()" #appForm="ngForm"><div class="two-col"><label>App name<input name="app-name" [(ngModel)]="appName" maxlength="80" required></label><label>App URL<input name="app-url" [(ngModel)]="appUrl" type="url" placeholder="https://your-app.example/" required></label></div><p class="muted">Use the app’s starting URL without a #fragment. HTTPS is supported, plus HTTP on localhost for development.</p><button class="primary" [disabled]="s.busy() || !appForm.valid">Save app</button></form></section>}`,
})
export class LauncherPage {
  s = inject(ManagerState);
  editing = signal(false);
  appId = ''; appName = ''; appUrl = '';

  editApp(app?: LaunchApp) { this.appId = app?.id || ''; this.appName = app?.name || ''; this.appUrl = app?.url || ''; this.editing.set(true); }
  saveApp() {
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('launchers'), { name: this.appName, url: this.appUrl, ...(this.appId ? { id: this.appId } : {}) });
      await this.s.loadLaunchers(); this.editing.set(false); this.s.notice.set('App saved to your dashboard.');
    });
  }
  removeApp(app: LaunchApp) {
    void this.s.perform(async () => {
      await this.s.api(this.s.forTarget('launchers', { id: app.id! }), { method: 'DELETE' });
      await this.s.loadLaunchers(); this.s.notice.set('App shortcut removed. Its storage permissions are unchanged.');
    });
  }
}
