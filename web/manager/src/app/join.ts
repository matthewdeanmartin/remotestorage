import { Component, OnInit, inject, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState } from './state';

interface InviteInfo { household: string; username: string | null; admin: boolean; expires: number }

/** Shown for `#/join?invite=...` to someone not signed in. */
@Component({
  selector: 'rs-join',
  imports: [FormsModule],
  template: `
<section class="auth-card"><span class="eyebrow">YOU’RE INVITED</span>
@if (info(); as i) {
  <h2>Join {{ i.household }}’s storage</h2>
  <p>Choose a password{{ i.username ? '' : ' and a username' }}. {{ i.admin ? 'You will be an administrator.' : '' }}</p>
  <form (ngSubmit)="join()" #joinForm="ngForm">
    <label>Username<input aria-label="Username" name="username" [(ngModel)]="username" [readonly]="!!i.username" pattern="[a-z0-9-]{1,32}" autocomplete="username" required><small>Lowercase letters, numbers, or hyphens.</small></label>
    <label>Password<input aria-label="Password" name="password" type="password" [(ngModel)]="password" minlength="4" autocomplete="new-password" required><small>4 characters or longer. No complexity rules.</small></label>
    <button class="primary full" [disabled]="s.busy() || !joinForm.valid">{{ s.busy() ? 'Please wait…' : 'Join and sign in' }}</button>
  </form>
} @else if (invalid()) {
  <h2>This invite cannot be used</h2><p>It has expired, was revoked, or was already used. Ask whoever sent it for a new one.</p>
  <button (click)="leave()">Go to sign in</button>
} @else {<p>Checking your invite…</p>}
@if (s.error()) {<p class="message error" role="alert">{{ s.error() }}</p>}
</section>`,
})
export class JoinCard implements OnInit {
  s = inject(ManagerState);
  info = signal<InviteInfo | null>(null);
  invalid = signal(false);
  username = ''; password = '';
  private token = new URLSearchParams(location.hash.split('?')[1] ?? '').get('invite') ?? '';

  ngOnInit() {
    fetch(`/manage/invite?${new URLSearchParams({ token: this.token })}`)
      .then(async r => { if (!r.ok) throw Error(); const i: InviteInfo = await r.json(); this.username = i.username ?? ''; this.info.set(i); })
      .catch(() => this.invalid.set(true));
  }
  join() {
    void this.s.perform(async () => {
      await this.s.post('join', { invite: this.token, username: this.username, password: this.password });
      this.password = '';
      history.replaceState(null, '', location.pathname);
      this.s.joining.set(false);
      this.s.view.set('launcher');
      await this.s.loadIdentity();
    });
  }
  leave() { history.replaceState(null, '', location.pathname); this.s.joining.set(false); }
}
