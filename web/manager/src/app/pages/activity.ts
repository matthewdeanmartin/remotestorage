import { Component, OnInit, inject, input, signal } from '@angular/core';
import { FormsModule } from '@angular/forms';
import { ManagerState } from '../state';

export interface ActivityEvent { seq: number; at: number; kind: string; actor: string; account: string; detail: string }

/** Plain words for each event kind. */
const WORDS: Record<string, string> = {
  'setup': 'set up the household', 'sign-in': 'signed in', 'sign-in-failed': 'failed sign-ins',
  'password-changed': 'changed the password', 'password-reset': 'reset the password',
  'account-created': 'created the account', 'account-deleted': 'deleted the account',
  'account-changed': 'changed role or quota', 'app-allowed': 'allowed an app',
  'app-revoked': 'revoked an app', 'app-narrowed': 'narrowed an app’s access',
  'token-created': 'created a developer token', 'module-deleted': 'deleted an app’s data',
  'export': 'downloaded all documents', 'history-discarded': 'discarded history',
  'restored': 'restored a document', 'settings-changed': 'changed household settings',
  'invite-created': 'created an invite', 'invite-revoked': 'revoked an invite',
  'invite-used': 'joined with an invite', 'sessions-ended': 'signed out other sessions',
};

/**
 * The durable security log. Members see what concerns their account; an
 * administrator's Activity page shows the whole household.
 */
@Component({
  selector: 'rs-activity',
  imports: [FormsModule],
  template: `
<section class="panel"><div class="panel-heading"><div><h2>{{ household() ? 'Household activity' : 'Recent activity' }}</h2>
<p>{{ household() ? 'Sign-ins, permissions and administration across the household. The newest ' + capacity() + ' events are kept.' : 'Sign-ins, apps and changes concerning ' + s.target() + '.' }}</p></div>
<button (click)="load()" [disabled]="loading()">Refresh</button></div>
@if (household()) {<div class="toolbar"><input aria-label="Filter activity" placeholder="Filter by person, kind or detail…" [(ngModel)]="filter"></div>}
<div class="table-wrap"><table><thead><tr><th>WHEN</th><th>WHO</th><th>WHAT</th><th>DETAIL</th></tr></thead><tbody>
@for (e of events(); track e.seq) {@if (visible(e)) {<tr [class.alert-row]="e.kind === 'sign-in-failed'"><td class="nowrap">{{ when(e.at) }}</td><td>{{ e.actor || 'someone' }}@if (e.account && e.account !== e.actor) {<small> → {{e.account}}</small>}</td><td>{{ words(e.kind) }}</td><td class="muted">{{ e.detail }}</td></tr>}}
@empty {<tr><td colspan="4" class="empty"><h3>No activity yet</h3></td></tr>}
</tbody></table></div></section>`,
})
export class ActivityPanel implements OnInit {
  s = inject(ManagerState);
  household = input(false);
  events = signal<ActivityEvent[]>([]);
  loading = signal(false);
  capacity = signal(0);
  filter = '';

  ngOnInit() { void this.load(); }

  async load() {
    this.loading.set(true);
    try {
      const r = await this.s.api<{ events: ActivityEvent[]; capacity: number }>(this.s.forTarget('activity', this.household() ? { all: '1' } : {}));
      this.events.set(r.events); this.capacity.set(r.capacity);
    } catch (e) { this.s.error.set(e instanceof Error ? e.message : 'Could not load activity.'); }
    finally { this.loading.set(false); }
  }

  words(kind: string) { return WORDS[kind] ?? kind; }
  when(seconds: number) { return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }); }
  visible(e: ActivityEvent) {
    const f = this.filter.trim().toLowerCase();
    return !f || [e.actor, e.account, e.kind, this.words(e.kind), e.detail].some(v => v.toLowerCase().includes(f));
  }
}

/** Admin page wrapper: the whole household's log. */
@Component({
  selector: 'rs-activity-page',
  imports: [ActivityPanel],
  template: `<rs-activity [household]="true" />`,
})
export class ActivityPage {}
