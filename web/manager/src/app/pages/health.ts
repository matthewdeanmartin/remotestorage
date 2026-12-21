import { Component, DestroyRef, inject, signal } from '@angular/core';
import { ManagerState } from '../state';

interface Sys {
  platform?: string; chip?: string; cores?: number; cpu_mhz?: number; build?: string; sdk?: string;
  uptime_ms?: number; reset_reason?: string; temp_c?: number | null; status?: string;
  heap?: { internal_free: number; internal_min: number; internal_total: number; psram_free: number; psram_min: number; psram_total: number };
  wifi?: { rssi: number; channel: number; ip: string; disconnects: number };
  net?: { requests: number; errors: number; handshake_ms_avg: number; tls_open: number; tls_slots: number; http_open: number; http_slots: number; rejected: number };
}
interface Check { id: string; status: string; summary: string }
interface AccountUse { username: string; admin: boolean; quota: number; used: number; documents: number; history_bytes: number }
interface Capacity {
  profile: { max_document: number; max_documents_per_account: number; max_documents_total: number | null; default_quota: number; max_accounts: number; history_count: number; history_seconds: number };
  accounts: number; documents: number; live_bytes: number; history_bytes: number; quota_total: number;
  disk: { total: number; free: number } | null; records: { used: number; total: number } | null; per_account: AccountUse[];
}
interface Meter { label: string; used: number; total: number; text: string; warn: number; fail: number }

@Component({
  selector: 'rs-health',
  template: `
<section class="panel padded"><div class="panel-heading"><div><h2>Storage capacity</h2><p>What the household can still store, against every limit of this server.</p></div><button (click)="load()" [disabled]="loading()">{{ loading() ? 'Refreshing…' : 'Refresh' }}</button></div>
@if (cap(); as c) {
  @for (m of meters(); track m.label) {
    <div class="meter-row"><div class="meter-label"><strong>{{m.label}}</strong><span>{{m.text}}</span></div>
    <div class="meter" role="meter" [attr.aria-label]="m.label" [attr.aria-valuenow]="pct(m)" aria-valuemin="0" aria-valuemax="100"><i [style.width.%]="pct(m)" [class.warn]="pct(m) >= m.warn" [class.fail]="pct(m) >= m.fail"></i></div></div>
  }
  @if (c.disk && c.quota_total > c.disk.total) {<p class="message warning" role="note">Quotas promise {{s.size(c.quota_total)}}, but documents have {{s.size(c.disk.total)}} of flash. Quotas are limits per person, not reservations: keep total use well below the flash size, or lower some quotas.</p>}
  <dl class="facts"><div><dt>Live documents</dt><dd>{{s.size(c.live_bytes)}}</dd></div><div><dt>Previous versions</dt><dd>{{s.size(c.history_bytes)}} (kept {{c.profile.history_count}} per account, {{days(c.profile.history_seconds)}})</dd></div><div><dt>Largest document</dt><dd>{{s.size(c.profile.max_document)}}</dd></div><div><dt>New-account quota</dt><dd>{{s.size(c.profile.default_quota)}} (machine default)</dd></div></dl>
  <div class="table-wrap"><table><thead><tr><th>ACCOUNT</th><th>USED</th><th>QUOTA</th><th>DOCUMENTS</th><th>HISTORY</th></tr></thead><tbody>
  @for (a of c.per_account; track a.username) {<tr><td><strong>{{a.username}}</strong></td><td>{{s.size(a.used)}}</td><td>{{s.size(a.quota)}}</td><td>{{a.documents}} / {{c.profile.max_documents_per_account}}</td><td>{{s.size(a.history_bytes)}}</td></tr>}
  </tbody></table></div>
}
</section>
<div class="two-col">
<section class="panel padded"><h2>Server</h2>
@if (sys(); as x) {
  <dl class="facts">@if (x.status) {<div><dt>Status</dt><dd><span [class]="'check ' + (x.status === 'healthy' ? 'ok' : 'warn')">{{x.status}}</span></dd></div>}
  <div><dt>Platform</dt><dd>{{x.platform}} @if (x.cores) {· {{x.cores}} cores} @if (x.cpu_mhz) {@ {{x.cpu_mhz}} MHz}</dd></div>
  <div><dt>Build</dt><dd>{{x.build}} @if (x.sdk) {· SDK {{x.sdk}}}</dd></div>
  <div><dt>Up for</dt><dd>{{uptime(x.uptime_ms || 0)}} @if (x.reset_reason) {· last start: {{x.reset_reason}}}</dd></div>
  @if (x.temp_c != null) {<div><dt>Chip temperature</dt><dd>{{x.temp_c}} °C</dd></div>}
  @if (x.heap?.internal_total; as total) {@if (x.heap; as h) {<div><dt>Internal RAM</dt><dd>{{s.size(h.internal_free)}} free of {{s.size(h.internal_total)}} (lowest {{s.size(h.internal_min)}})</dd></div>
  @if (h.psram_total) {<div><dt>PSRAM</dt><dd>{{s.size(h.psram_free)}} free of {{s.size(h.psram_total)}}</dd></div>}}}
  @if (x.wifi?.ip) {@if (x.wifi; as w) {<div><dt>Wi-Fi</dt><dd>{{w.rssi}} dBm ({{strength(w.rssi)}}) · channel {{w.channel}} · {{w.ip}} · {{w.disconnects}} disconnects</dd></div>}}
  @if (x.net; as n) {<div><dt>Connections</dt><dd>@if (n.tls_slots) {{{n.tls_open}}/{{n.tls_slots}} HTTPS, {{n.http_open}}/{{n.http_slots}} HTTP · }{{n.requests}} requests, {{n.errors}} errors, {{n.rejected}} turned away @if (n.handshake_ms_avg) {· TLS handshake {{n.handshake_ms_avg}} ms}</dd></div>}
  </dl>
} @else {<p class="muted">{{ loading() ? 'Loading…' : 'Server facts are unavailable.' }}</p>}
</section>
<section class="panel padded"><h2>Health checks</h2>
@if (checks().length) {
  <ul class="checks">@for (c of checks(); track c.id) {<li><span [class]="'check ' + c.status">{{c.status}}</span><div><strong>{{c.id}}</strong><small>{{c.summary}}</small></div></li>}</ul>
} @else {<p class="muted">The desktop server does not run health checks; the board does (the SRE bot reads the same list).</p>}
</section></div>`,
})
export class HealthPage {
  s = inject(ManagerState);
  sys = signal<Sys | null>(null);
  cap = signal<Capacity | null>(null);
  checks = signal<Check[]>([]);
  meters = signal<Meter[]>([]);
  loading = signal(false);

  constructor() {
    void this.load();
    const timer = setInterval(() => void this.load(), 15000);
    inject(DestroyRef).onDestroy(() => clearInterval(timer));
  }

  async load() {
    if (this.loading()) return;
    this.loading.set(true);
    try {
      const [sys, cap, health] = await Promise.all([
        fetch('/api/v1/sys').then(r => (r.ok ? r.json() : null)).catch(() => null),
        this.s.api<Capacity>(this.s.forTarget('capacity')),
        fetch('/.well-known/ops/health').then(r => (r.ok ? r.json() : null)).catch(() => null),
      ]);
      this.sys.set(sys); this.cap.set(cap); this.checks.set(health?.checks ?? []);
      this.meters.set(this.toMeters(cap));
    } catch (e) {
      this.s.error.set(e instanceof Error ? e.message : 'Could not load server health.');
    } finally {
      this.loading.set(false);
    }
  }

  toMeters(c: Capacity): Meter[] {
    const out: Meter[] = [];
    if (c.disk) out.push({ label: 'Flash for documents', used: c.disk.total - c.disk.free, total: c.disk.total, text: `${this.s.size(c.disk.total - c.disk.free)} of ${this.s.size(c.disk.total)}`, warn: 80, fail: 95 });
    if (c.records) out.push({ label: 'Record slots', used: c.records.used, total: c.records.total, text: `${c.records.used} of ${c.records.total} (one page stays free for compaction)`, warn: 70, fail: 85 });
    if (c.profile.max_documents_total != null) out.push({ label: 'Household documents', used: c.documents, total: c.profile.max_documents_total, text: `${c.documents} of ${c.profile.max_documents_total}`, warn: 80, fail: 95 });
    out.push({ label: 'Accounts', used: c.accounts, total: c.profile.max_accounts, text: `${c.accounts} of ${c.profile.max_accounts}`, warn: 90, fail: 100 });
    return out;
  }
  pct(m: Meter) { return m.total > 0 ? Math.min(100, Math.round((m.used * 100) / m.total)) : 0; }
  days(seconds: number) { const d = Math.round(seconds / 86400); return d === 1 ? '1 day' : `${d} days`; }
  uptime(ms: number) {
    const m = Math.floor(ms / 60000), h = Math.floor(m / 60), d = Math.floor(h / 24);
    return d ? `${d} d ${h % 24} h` : h ? `${h} h ${m % 60} min` : `${m} min`;
  }
  strength(rssi: number) { return rssi >= -60 ? 'good' : rssi >= -72 ? 'fair' : rssi >= -80 ? 'weak' : 'poor'; }
}
