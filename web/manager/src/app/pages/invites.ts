import { Component, OnInit, inject, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState } from '../state';

interface Invite { id: string; username: string | null; admin: boolean; quota: number | null; expires: number; created_by: string }

/** Administrators invite people instead of choosing passwords for them. */
@Component({
  selector: 'rs-invites',
  imports: [FormsModule],
  template: `
<section class="panel padded"><h2>Invite someone</h2>
<p class="muted">They open the link, choose their own password and are signed in. A link works once and expires.</p>
<form (ngSubmit)="create()" #inviteForm="ngForm"><div class="two-col">
<label>Username (optional)<input name="invite-username" [(ngModel)]="username" pattern="[a-z0-9-]{1,32}" autocomplete="off"><small>Leave empty to let them choose.</small></label>
<label>Link expires after<select name="invite-days" [(ngModel)]="days"><option [ngValue]="1">1 day</option><option [ngValue]="3">3 days</option><option [ngValue]="7">7 days</option><option [ngValue]="30">30 days</option></select></label></div>
<label class="checkbox"><input type="checkbox" name="invite-admin" [(ngModel)]="admin"> Administrator access</label>
<button class="primary" [disabled]="s.busy() || !inviteForm.valid">Create invite link</button></form>
@if (link()) {<div class="message" role="status" aria-label="Invite link"><p><strong>Send this link privately.</strong> It is shown only now.</p><code>{{link()}}</code><div class="button-row"><button (click)="copy()">Copy link</button></div></div>}
@if (invites().length) {<h3>Waiting to be used</h3>
<div class="table-wrap"><table><thead><tr><th>FOR</th><th>ROLE</th><th>EXPIRES</th><th>BY</th><th></th></tr></thead><tbody>
@for (i of invites(); track i.id) {<tr><td>{{ i.username || 'anyone (they choose)' }}</td><td>{{ i.admin ? 'Administrator' : 'Member' }}</td><td>{{ when(i.expires) }}</td><td>{{ i.created_by }}</td><td><button class="danger-link" (click)="revoke(i)" [disabled]="s.busy()">Revoke invite</button></td></tr>}
</tbody></table></div>}
</section>`,
})
export class InvitesPanel implements OnInit {
  s = inject(ManagerState);
  invites = signal<Invite[]>([]);
  link = signal('');
  username = ''; admin = false; days = 7;

  ngOnInit() { this.load().catch(e => this.s.error.set(e instanceof Error ? e.message : 'Could not load invites.')); }
  async load() { this.invites.set((await this.s.api<{ invites: Invite[] }>('invites')).invites); }

  create() {
    void this.s.perform(async () => {
      const r = await this.s.post<{ token: string }>('invites', { username: this.username || null, admin: this.admin, days: this.days });
      this.link.set(`${location.origin}/#/join?invite=${encodeURIComponent(r.token)}`);
      this.username = ''; this.admin = false;
      await this.load();
    });
  }
  copy() { void navigator.clipboard.writeText(this.link()).then(() => this.s.notice.set('Invite link copied.')); }
  revoke(i: Invite) {
    void this.s.perform(async () => {
      await this.s.api(`invites?${new URLSearchParams({ id: i.id })}`, { method: 'DELETE' });
      await this.load(); this.s.notice.set('Invite revoked.');
    });
  }
  when(seconds: number) { return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }); }
}
