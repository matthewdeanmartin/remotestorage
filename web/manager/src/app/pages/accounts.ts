import { Component, effect, inject } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState } from '../state';
import { InvitesPanel } from './invites';

@Component({
  selector: 'rs-accounts',
  imports: [FormsModule, InvitesPanel],
  template: `
<section class="panel"><div class="panel-heading"><div><h2>Everyone in your household</h2><p>Administrators can manage all accounts, documents, and app permissions.</p></div></div><div class="table-wrap"><table><thead><tr><th>USERNAME</th><th>ROLE</th><th>STORAGE USED</th><th></th></tr></thead><tbody>@for(person of s.people();track person.username){<tr><td><strong>{{person.username}}</strong></td><td><span class="role" [class.admin]="person.admin">{{person.admin ? 'Administrator' : 'Member'}}</span></td><td>{{s.size(person.used)}} / {{s.size(person.quota)}}</td><td><button (click)="s.changeTarget(person.username)">Manage {{person.username}}</button></td></tr>}</tbody></table></div></section>
<rs-invites />
<div class="two-col"><section class="panel padded"><h2>Create an account</h2><form (ngSubmit)="createUser()" #newForm="ngForm"><label>New username<input name="new-username" [(ngModel)]="newUsername" pattern="[a-z0-9-]{1,32}" autocomplete="off" required></label><label>Initial password<input aria-label="Initial password" name="initial-password" type="password" autocomplete="new-password" [(ngModel)]="newPassword" minlength="4" required><small>4 characters or longer. No complexity rules.</small></label><label class="checkbox"><input type="checkbox" name="admin" [(ngModel)]="newAdmin"> Administrator access</label><button class="primary" [disabled]="s.busy() || !newForm.valid">Create account</button></form></section>
<section class="panel padded"><h2>Manage {{s.target()}}</h2><form (ngSubmit)="saveUser()" #quotaForm="ngForm"><label>Storage quota (MiB)<input name="quota" type="number" min="0" max="1048576" step="any" [(ngModel)]="quotaMiB" required></label><label class="checkbox"><input type="checkbox" name="role" [(ngModel)]="roleAdmin"> Administrator access</label><button [disabled]="s.busy() || !quotaForm.valid">Save account settings</button></form><p><button class="text-button" (click)="s.navigate('account')">Reset this account’s password →</button></p><hr><h3 class="danger-text">Delete account</h3><p class="muted">Deletes {{s.target()}} and all their stored documents, sessions, and app permissions.</p><form (ngSubmit)="deleteUser()"><label>Type {{s.target()}} to confirm<input name="confirm-delete" [(ngModel)]="confirmDelete" autocomplete="off"></label><button class="danger" [disabled]="s.busy() || confirmDelete!==s.target()">Delete account</button></form></section></div>`,
})
export class AccountsPage {
  s = inject(ManagerState);
  newUsername = ''; newPassword = ''; newAdmin = false;
  quotaMiB = 16; roleAdmin = false; confirmDelete = '';

  constructor() {
    // Follow the selected account: its quota and role fill the form.
    effect(() => {
      const person = this.s.people().find(p => p.username === this.s.target());
      if (person) { this.quotaMiB = person.quota / 1048576; this.roleAdmin = person.admin; }
      this.confirmDelete = '';
    });
  }

  createUser() {
    void this.s.perform(async () => {
      await this.s.post('users', { username: this.newUsername, password: this.newPassword, admin: this.newAdmin });
      this.s.notice.set(`Account ${this.newUsername} created.`);
      this.newUsername = ''; this.newPassword = ''; this.newAdmin = false;
      await this.s.refresh();
    });
  }
  saveUser() {
    void this.s.perform(async () => {
      await this.s.post(this.s.forTarget('user'), { admin: this.roleAdmin, quota: Math.round(this.quotaMiB * 1048576) });
      const target = this.s.target();
      await this.s.loadIdentity();
      if (this.s.me()?.admin && target !== this.s.target()) await this.s.chooseTarget(target);
      this.s.notice.set('Account permissions and quota saved.');
    });
  }
  deleteUser() {
    void this.s.perform(async () => {
      if (this.confirmDelete !== this.s.target()) throw Error('Type the account username to confirm deletion.');
      await this.s.api(this.s.forTarget('user'), { method: 'DELETE' });
      if (this.s.target() === this.s.me()?.username) this.s.me.set(null);
      else await this.s.chooseTarget(this.s.me()!.username);
      this.s.notice.set('Account and its documents deleted.');
    });
  }
}
