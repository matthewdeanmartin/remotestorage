import { Component, inject } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState } from '../state';
import { ActivityPanel } from './activity';

@Component({
  selector: 'rs-account',
  imports: [FormsModule, ActivityPanel],
  template: `
<div class="two-col"><section class="panel padded"><h2>Account details</h2><p class="muted">Your storage address for compatible apps</p><code>{{s.target()}}&#64;{{s.me()!.storage_address.split('@')[1]}}</code><hr><h3>Browser sessions</h3><p>{{s.summary()?.sessions}} active sessions</p><button (click)="clearSessions()" [disabled]="s.busy()">Sign out other sessions</button></section>
<section class="panel padded"><h2>Take your data with you</h2><p class="muted">One zip file with every document in {{s.target()}}’s storage, in its original form, plus a list of paths and content types. Nothing is removed.</p><a class="button-link" [href]="'/manage/export?' + query()" download>Download all documents (.zip)</a></section>
<section class="panel padded"><h2>{{self() ? 'Change your password' : 'Reset account password'}}</h2><p class="muted">Changing a password signs out that account’s browsers and revokes its app access.</p><form (ngSubmit)="changePassword()" #passwordForm="ngForm"><label>New password<input aria-label="New password" name="new-password" type="password" autocomplete="new-password" [(ngModel)]="password" minlength="4" required><small>4 characters or longer. No complexity rules.</small></label><button class="primary" [disabled]="s.busy() || !passwordForm.valid">{{self() ? 'Change password' : 'Reset password'}}</button></form></section></div>
<rs-activity />`,
})
export class AccountPage {
  s = inject(ManagerState);
  password = '';
  self() { return this.s.target() === this.s.me()!.username; }
  query() { return new URLSearchParams({ user: this.s.target() }).toString(); }
  changePassword() {
    void this.s.perform(async () => {
      const result = await this.s.post<{ signed_out: boolean }>(this.s.forTarget('password'), { password: this.password });
      this.password = '';
      if (result.signed_out) { this.s.me.set(null); this.s.notice.set('Password changed. Sign in again.'); }
      else { await this.s.refresh(); this.s.notice.set('Password reset. Existing sessions and app access revoked.'); }
    });
  }
  clearSessions() {
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('sessions'));
      await this.s.refresh(); this.s.notice.set('Other sessions signed out.');
    });
  }
}
