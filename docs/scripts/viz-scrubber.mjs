/**
 * Single-source-of-truth project, tenant, module, clinical-domain, and tracker
 * scrubber + leak detector for public marketing visualizations.
 *
 * Every forbidden leak check is derived directly from ALIAS_RULES so no mapped
 * identifier can ever be omitted from the Continuous Integration assertion.
 */

// Ordered longest / most-specific first.
// `boundary: 'word'` wraps with (?<![A-Za-z])...(?![A-Za-z]) so substrings inside
// ordinary English words (e.g. "toc" inside "protocol", "fh" inside hex) never collide.
// `boundary: 'substr'` matches anywhere (safe for distinctive compound roots).
export const ALIAS_RULES = [
  // 1. Workspace & developer paths
  { pattern: '/opt/all_hail_ai/omnibox', replacement: 'workspace/meridian-mono', boundary: 'substr', flags: 'gi' },
  { pattern: 'opt/all_hail_ai/omnibox', replacement: 'workspace/meridian-mono', boundary: 'substr', flags: 'gi' },
  { pattern: 'Users/stevebrownlee', replacement: 'Users/dev', boundary: 'substr', flags: 'gi' },
  { pattern: 'stevebrownlee', replacement: 'dev', boundary: 'substr', flags: 'gi' },
  { pattern: 'all_hail_ai', replacement: 'meridian', boundary: 'substr', flags: 'gi' },
  { pattern: '@allhailai/core-ui', replacement: '@meridian/ui-kit', boundary: 'substr', flags: 'gi' },
  { pattern: '@allhailai/design-system', replacement: '@meridian/design-system', boundary: 'substr', flags: 'gi' },
  { pattern: '@allhailai', replacement: '@meridian', boundary: 'substr', flags: 'gi' },
  { pattern: 'allhailai', replacement: 'meridian', boundary: 'substr', flags: 'gi' },
  { pattern: 'allhail', replacement: 'meridian', boundary: 'substr', flags: 'gi' },
  { pattern: 'omnibox', replacement: 'meridian-mono', boundary: 'substr', flags: 'gi' },

  // 2. Shared core library & UI packages
  { pattern: 'core-libs/libcore.worktrees', replacement: 'packages/shared-core.worktrees', boundary: 'substr', flags: 'gi' },
  { pattern: 'core-libs/libcore', replacement: 'packages/shared-core', boundary: 'substr', flags: 'gi' },
  { pattern: 'core-libs', replacement: 'packages', boundary: 'word', flags: 'gi' },
  { pattern: 'check-libcore-parity', replacement: 'check-core-parity', boundary: 'substr', flags: 'gi' },
  { pattern: 'libcore-pin', replacement: 'shared-core-pin', boundary: 'substr', flags: 'gi' },
  { pattern: 'libcore_path', replacement: 'shared_core_path', boundary: 'substr', flags: 'gi' },
  { pattern: 'libcore_app_id', replacement: 'shared_core_app_id', boundary: 'substr', flags: 'gi' },
  { pattern: 'Libcore', replacement: 'SharedCore', boundary: 'substr', flags: 'g' },
  { pattern: 'libcore', replacement: 'shared-core', boundary: 'substr', flags: 'gi' },
  { pattern: 'core-ui', replacement: 'ui-kit', boundary: 'word', flags: 'gi' },

  // 3. Tenants & client namespaces
  { pattern: 'firsthand-helpinghand2', replacement: 'summit-ops', boundary: 'substr', flags: 'gi' },
  { pattern: '@firsthandcares', replacement: '@summit-ops', boundary: 'substr', flags: 'gi' },
  { pattern: 'firsthandcares', replacement: 'summit-ops', boundary: 'substr', flags: 'gi' },
  { pattern: 'helpinghand2', replacement: 'summit-ops', boundary: 'substr', flags: 'gi' },
  { pattern: 'helpinghand', replacement: 'summit-ops', boundary: 'substr', flags: 'gi' },
  { pattern: 'Firsthand', replacement: 'SummitOps', boundary: 'substr', flags: 'g' },
  { pattern: 'firsthand', replacement: 'summit-ops', boundary: 'substr', flags: 'gi' },
  { pattern: 'harborwellhealth', replacement: 'beacon-desk', boundary: 'substr', flags: 'gi' },
  { pattern: 'HarborwellHealth', replacement: 'BeaconDesk', boundary: 'substr', flags: 'g' },
  { pattern: 'Harborwell', replacement: 'BeaconDesk', boundary: 'substr', flags: 'g' },
  { pattern: 'harborwell', replacement: 'beacon-desk', boundary: 'substr', flags: 'gi' },
  { pattern: 'harbor.worktrees', replacement: 'beacon-desk.worktrees', boundary: 'substr', flags: 'gi' },
  { pattern: 'Harbor', replacement: 'BeaconDesk', boundary: 'word', flags: 'g' },
  { pattern: 'harbor', replacement: 'beacon-desk', boundary: 'word', flags: 'gi' },
  { pattern: 'aha-internal', replacement: 'meridian-internal', boundary: 'substr', flags: 'gi' },
  { pattern: 'Acme', replacement: 'AtlasFlow', boundary: 'word', flags: 'g' },
  { pattern: 'acme', replacement: 'atlas-flow', boundary: 'word', flags: 'gi' },
  { pattern: 'FhWeb', replacement: 'SummitWeb', boundary: 'word', flags: 'g' },
  { pattern: 'fh_web', replacement: 'summit_web', boundary: 'word', flags: 'gi' },
  { pattern: 'FH', replacement: 'Summit', boundary: 'word', flags: 'g' },
  { pattern: 'fh', replacement: 'summit', boundary: 'word', flags: 'gi' },
  { pattern: 'TNT', replacement: 'TenantApp', boundary: 'word', flags: 'g' },
  { pattern: 'tnt', replacement: 'tenant_app', boundary: 'word', flags: 'gi' },

  // 4. Auxiliary internal projects & spec tooling
  { pattern: '.pilot/specs', replacement: '.specs/plans', boundary: 'substr', flags: 'gi' },
  { pattern: '.pilot', replacement: '.specs', boundary: 'substr', flags: 'gi' },
  { pattern: 'PILOT', replacement: 'SpecFlow', boundary: 'word', flags: 'g' },
  { pattern: 'pilot', replacement: 'specflow', boundary: 'word', flags: 'gi' },
  { pattern: 'superpowers', replacement: 'generic-templates', boundary: 'word', flags: 'gi' },
  { pattern: "Bob's Adventure", replacement: 'Interactive Scenario', boundary: 'substr', flags: 'gi' },
  { pattern: 'soar_users', replacement: 'orbit_users', boundary: 'substr', flags: 'gi' },
  { pattern: '@soar_users', replacement: '@orbit_users', boundary: 'substr', flags: 'gi' },
  { pattern: 'soar', replacement: 'orbit', boundary: 'word', flags: 'gi' },
  { pattern: '@strive', replacement: '@vela', boundary: 'substr', flags: 'gi' },
  { pattern: 'strive', replacement: 'vela', boundary: 'word', flags: 'gi' },
  { pattern: 'cortex', replacement: 'pulse', boundary: 'word', flags: 'gi' },
  { pattern: 'radp', replacement: 'gatekeeper', boundary: 'word', flags: 'gi' },
  { pattern: 'aws-staging-ops', replacement: 'cloud-staging-ops', boundary: 'substr', flags: 'gi' },

  // 5. Clinical / healthcare domain fingerprints -> clean multi-tenant SaaS equivalents
  { pattern: 'agentic-patient-record', replacement: 'agentic-account-record', boundary: 'substr', flags: 'gi' },
  { pattern: 'patient-agent', replacement: 'support-agent', boundary: 'substr', flags: 'gi' },
  { pattern: 'patient_agent', replacement: 'support_agent', boundary: 'substr', flags: 'gi' },
  { pattern: 'PatientAgent', replacement: 'SupportAgent', boundary: 'substr', flags: 'g' },
  { pattern: 'PatientScope', replacement: 'AccountScope', boundary: 'substr', flags: 'g' },
  { pattern: 'patient_scope', replacement: 'account_scope', boundary: 'substr', flags: 'gi' },
  { pattern: 'patient_id', replacement: 'account_id', boundary: 'substr', flags: 'gi' },
  { pattern: 'Patients.Patient', replacement: 'Accounts.Member', boundary: 'substr', flags: 'g' },
  { pattern: 'Patients', replacement: 'Members', boundary: 'word', flags: 'g' },
  { pattern: 'patients', replacement: 'members', boundary: 'word', flags: 'gi' },
  { pattern: 'Patient', replacement: 'Member', boundary: 'word', flags: 'g' },
  { pattern: 'patient', replacement: 'member', boundary: 'word', flags: 'gi' },
  { pattern: 'circle of care', replacement: 'authorized team scope', boundary: 'substr', flags: 'gi' },
  { pattern: 'circle-of-care', replacement: 'authorized-team-scope', boundary: 'substr', flags: 'gi' },
  { pattern: 'ADT', replacement: 'EventSync', boundary: 'word', flags: 'g' },
  { pattern: 'adt_handoff', replacement: 'event_handoff', boundary: 'substr', flags: 'gi' },
  { pattern: 'staging_adt', replacement: 'staging_event', boundary: 'substr', flags: 'gi' },
  { pattern: 'adt', replacement: 'event-sync', boundary: 'word', flags: 'gi' },
  { pattern: 'Medical Loss Ratio', replacement: 'Operational Efficiency Ratio', boundary: 'substr', flags: 'gi' },
  { pattern: 'hospitalizations', replacement: 'escalations', boundary: 'word', flags: 'gi' },
  { pattern: 'medication-adherence', replacement: 'renewal-adherence', boundary: 'substr', flags: 'gi' },
  { pattern: 'Medication Adherence', replacement: 'Renewal Adherence', boundary: 'substr', flags: 'gi' },
  { pattern: 'IsjWorkflow', replacement: 'IntakeWorkflow', boundary: 'substr', flags: 'g' },
  { pattern: 'get_isj_workflow', replacement: 'get_intake_workflow', boundary: 'substr', flags: 'gi' },
  { pattern: 'isj_workflow', replacement: 'intake_workflow', boundary: 'substr', flags: 'gi' },
  { pattern: 'isj', replacement: 'intake', boundary: 'word', flags: 'gi' },
  { pattern: 'psj', replacement: 'routing', boundary: 'word', flags: 'gi' },
  { regex: /(?<![A-Za-z])AC-(\d+)/gi, leakRegex: /(?<![A-Za-z])AC-\d+/gi, label: 'AC-*', replacement: 'REQ-$1' },
  { pattern: 'cdi_workflows', replacement: 'triage_workflows', boundary: 'substr', flags: 'gi' },
  { pattern: 'cdi', replacement: 'triage', boundary: 'word', flags: 'gi' },
  { pattern: 'toc_intakes', replacement: 'handoff_intakes', boundary: 'substr', flags: 'gi' },
  { pattern: 'toc_intake', replacement: 'handoff_intake', boundary: 'substr', flags: 'gi' },
  { pattern: 'toc', replacement: 'handoff', boundary: 'word', flags: 'gi' },
  { pattern: 'hedis', replacement: 'sla-metrics', boundary: 'word', flags: 'gi' },
  { pattern: 'econsent', replacement: 'e-sign', boundary: 'word', flags: 'gi' },
  { pattern: 'gcal-sync', replacement: 'calendar-sync', boundary: 'substr', flags: 'gi' },
  { pattern: 'gcal', replacement: 'calendar', boundary: 'word', flags: 'gi' },

  // 6. Issue tracker & clinical code prefixes (must run before standalone AHA word rule)
  { regex: /(?<![A-Za-z])HWH-(\d+)/g, leakRegex: /(?<![A-Za-z])HWH-\d+/gi, label: 'HWH-*', replacement: 'OPS-$1' },
  { regex: /(?<![A-Za-z])hwh-(\d+)/g, leakRegex: /(?<![A-Za-z])hwh-\d+/gi, label: 'hwh-*', replacement: 'ops-$1' },
  { regex: /(?<![A-Za-z])AHA-(\d+)/g, leakRegex: /(?<![A-Za-z])AHA-\d+/gi, label: 'AHA-*', replacement: 'CORE-$1' },
  { regex: /(?<![A-Za-z])aha-(\d+)/g, leakRegex: /(?<![A-Za-z])aha-\d+/gi, label: 'aha-*', replacement: 'core-$1' },
  { regex: /(?<![A-Za-z])AVI-(\d+)/gi, leakRegex: /(?<![A-Za-z])AVI-\d+/gi, label: 'AVI-*', replacement: 'FLOW-$1' },
  { regex: /(?<![A-Za-z])TEM-(\d+)/gi, leakRegex: /(?<![A-Za-z])TEM-\d+/gi, label: 'TEM-*', replacement: 'SYNC-$1' },
  { regex: /(?<![A-Za-z])DENS-(\d+)/gi, leakRegex: /(?<![A-Za-z])DENS-\d+/gi, label: 'DENS-*', replacement: 'UI-$1' },
  { regex: /(?<![A-Za-z])ICD-(\d+)/gi, leakRegex: /(?<![A-Za-z])ICD-\d+/gi, label: 'ICD-*', replacement: 'CODE-$1' },

  // 7. Standalone org acronym fallback
  { pattern: 'AHA', replacement: 'Meridian', boundary: 'word', flags: 'g' },
  { pattern: 'aha', replacement: 'meridian', boundary: 'word', flags: 'gi' },
];

function escapeRegex(lit) {
  return lit.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function compileRuleRegex(rule, forceCaseInsensitive = false) {
  if (rule.regex && !forceCaseInsensitive) return rule.regex;
  if (rule.leakRegex && forceCaseInsensitive) return rule.leakRegex;
  const escaped = escapeRegex(rule.pattern);
  const body =
    rule.boundary === 'word'
      ? `(?<![A-Za-z])${escaped}(?![A-Za-z])`
      : escaped;
  const flags = forceCaseInsensitive ? 'gi' : rule.flags || 'gi';
  return new RegExp(body, flags);
}

const COMPILED_REPLACEMENTS = ALIAS_RULES.map((rule) => ({
  label: rule.label || rule.pattern,
  re: compileRuleRegex(rule, false),
  replacement: rule.replacement,
}));

// Single-source-of-truth leak detectors derived from ALIAS_RULES
const COMPILED_LEAK_CHECKS = (() => {
  const seen = new Set();
  const checks = [];
  for (const rule of ALIAS_RULES) {
    const key = (rule.label || rule.pattern).toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    checks.push({
      token: rule.label || rule.pattern,
      re: compileRuleRegex(rule, true),
    });
  }
  return checks;
})();

export function scrubText(input) {
  if (input == null) return '';
  let out = String(input);
  for (const { re, replacement } of COMPILED_REPLACEMENTS) {
    out = out.replace(re, replacement);
  }
  return out;
}

export function scrubPath(rawPath) {
  if (!rawPath) return '';
  const cleaned = scrubText(rawPath).replace(/^\/+/, '');
  return cleaned;
}

export function scrubTags(tags) {
  if (!Array.isArray(tags)) return [];
  const out = [];
  const seen = new Set();
  for (const t of tags) {
    const s = scrubText(String(t)).trim().toLowerCase();
    if (s && !seen.has(s)) {
      seen.add(s);
      out.push(s);
    }
  }
  return out;
}

export function findForbiddenLeaks(text) {
  if (!text) return [];
  const hay = String(text);
  const found = [];
  for (const { token, re } of COMPILED_LEAK_CHECKS) {
    re.lastIndex = 0;
    const match = re.exec(hay);
    if (match) {
      const idx = match.index;
      const context = hay.slice(Math.max(0, idx - 24), Math.min(hay.length, idx + match[0].length + 24));
      found.push({ token, matched: match[0], context });
    }
  }
  return found;
}

export function assertZeroLeaks(label, payloadString) {
  const leaks = findForbiddenLeaks(payloadString);
  if (leaks.length > 0) {
    const detail = leaks
      .slice(0, 8)
      .map((l) => `${l.token} ("${l.matched}" in "...${l.context}...")`)
      .join('; ');
    throw new Error(`Zero-leak gate failed for ${label}: ${leaks.length} leak(s): ${detail}`);
  }
}
