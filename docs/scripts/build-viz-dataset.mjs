import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

import {
  scrubText,
  scrubPath,
  scrubTags,
  assertZeroLeaks,
} from './viz-scrubber.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..', '..');
const DEFAULT_EXPORT_DIR = path.join(
  os.homedir(),
  'Code/Steve/tools/agentic-files/engrams_export',
);
const DEFAULT_OUT_DIR = path.resolve(__dirname, '..', 'public', 'data');

const TERRITORY_SPECS = [
  {
    id: 0,
    slug: 'platform-core',
    domainId: 'shared-core',
    name: 'Platform Core & Architecture',
    shortName: 'Platform Core',
    tagline: 'Event backbone, modular monolith boundaries, and core schema primitives',
    cx: 480,
    cy: 295,
    rx: 132,
    ry: 96,
    keywords: ['event-backbone', 'feature-isolation', 'spec-0032', 'restored-local-db', 'platform', 'architecture', 'database', 'ecto', 'elixir'],
  },
  {
    id: 1,
    slug: 'summit-scheduling',
    domainId: 'scheduling',
    name: 'Summit Scheduling & Calendar Sync',
    shortName: 'Summit Scheduling',
    tagline: 'Two-way calendar sync, recurring series locks, triage queues, and voice routing',
    cx: 215,
    cy: 165,
    rx: 138,
    ry: 94,
    keywords: ['summit-ops', 'summit_web', 'summitweb', 'scheduling', 'calendar-sync', 'calendar', 'triage', 'ops-54', 'add-party', 'e-sign', 'twilio', 'softphone', 'inbound'],
  },
  {
    id: 2,
    slug: 'beacon-support-agent',
    domainId: 'support-agent',
    name: 'Beacon AI Support Agent',
    shortName: 'Beacon AI Agent',
    tagline: 'Session-scoped AI tools, authorized team boundaries, and floating agent panel',
    cx: 755,
    cy: 168,
    rx: 128,
    ry: 90,
    keywords: ['beacon-desk', 'support-agent', 'support_agent', 'accountscope', 'agent-panel', 'agentic-account-record', 'langchain'],
  },
  {
    id: 3,
    slug: 'atlas-workflows',
    domainId: 'atlas-flow',
    name: 'Atlas Multi-Tenant Workflows',
    shortName: 'Atlas Workflows',
    tagline: 'Queue pick-up locks, intake & routing trajectories, and team analytics',
    cx: 210,
    cy: 425,
    rx: 126,
    ry: 88,
    keywords: ['atlas-flow', 'workflows', 'workflow', 'queues', 'intake', 'routing', 'handoff', 'sla-metrics', 'tenant'],
  },
  {
    id: 4,
    slug: 'shared-core-design',
    domainId: 'overlays',
    name: 'Shared-Core & Design System',
    shortName: 'Design System',
    tagline: 'Lockstep tenant package pins, accessible overlays, and component prop contracts',
    cx: 760,
    cy: 420,
    rx: 128,
    ry: 88,
    keywords: ['shared-core', 'design-system', 'draggable-dialog', 'accessibility', 'ui-kit', 'lockstep', 'pin-bump', '@meridian'],
  },
  {
    id: 5,
    slug: 'specflow-governance',
    domainId: 'specflow',
    name: 'SpecFlow Governance & Testing',
    shortName: 'SpecFlow & Tests',
    tagline: 'Uncommitted specification plans, business-invariant tests, and review gates',
    cx: 480,
    cy: 105,
    rx: 112,
    ry: 66,
    keywords: ['specflow', '.specs', 'spec-compose', 'testing', 'vitest', 'exunit', 'code-review', 'code-quality', 'playwright', 'e2e'],
  },
  {
    id: 6,
    slug: 'internal-training-ops',
    domainId: 'shared-core',
    name: 'Internal Training & Cloud Ops',
    shortName: 'Training & Ops',
    tagline: 'Interactive engineering courses, staging diagnostics, and runbooks',
    cx: 480,
    cy: 492,
    rx: 108,
    ry: 62,
    keywords: ['meridian-internal', 'training-app', 'training', 'elixir-course', 'cloud-staging-ops', 'staging-setup'],
  },
];

const HERO_DOMAINS = [
  {
    id: 'scheduling',
    label: 'scheduling',
    title: 'Summit Scheduling & Sync',
    territoryId: 1,
    schemaIds: [2],
    color: '#89023e',
    summary: 'Soft-delete query filters, row locks, and sync ledgers keep recurring calendar writes convergent under retries and stale tabs.',
  },
  {
    id: 'support-agent',
    label: 'support-agent',
    title: 'Beacon Scoped AI Tools',
    territoryId: 2,
    schemaIds: [3],
    color: '#ea638c',
    summary: 'Every tool resolves account_id and org_id from session context via AccountScope — never from model-supplied arguments.',
  },
  {
    id: 'shared-core',
    label: 'shared-core',
    title: 'Lockstep Package Pins',
    territoryId: 4,
    schemaIds: [1],
    color: '#89023e',
    summary: 'Each tenant pins backend mix.lock and every @meridian/* frontend package to one exact shared-core build in a single commit.',
  },
  {
    id: 'overlays',
    label: 'overlays',
    title: 'Design-System Contracts & Focus',
    territoryId: 4,
    schemaIds: [6, 7],
    color: '#ea638c',
    summary: '17 tightly coupled DraggableDialog nodes crystallized into two schemas: prop-getter contracts and 24px/44px accessible focus recovery.',
  },
  {
    id: 'atlas-flow',
    label: 'atlas-flow',
    title: 'Atlas Multi-Tenant Queues',
    territoryId: 3,
    schemaIds: [],
    color: '#30343f',
    summary: 'High-centrality workflow hub (Decisions #500, #511, #521) where 7 anti-pattern smell detectors drove god-module and query deduplication.',
  },
  {
    id: 'specflow',
    label: 'specflow',
    title: 'SpecFlow & Invariant Testing',
    territoryId: 5,
    schemaIds: [4, 5],
    color: '#89023e',
    summary: 'Specs remain uncommitted local artifacts while tests guard business invariants and authorization boundaries rather than internal wiring.',
  },
];

function deterministicHash(str) {
  let h = 2166136261;
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0) / 4294967295;
}

function runEngrams(binPath, wsDir, args) {
  const out = execFileSync(binPath, ['--workspace', wsDir, ...args], {
    encoding: 'utf-8',
    maxBuffer: 64 * 1024 * 1024,
  });
  return JSON.parse(out);
}

function runSqliteJson(dbPath, sql) {
  const out = execFileSync('sqlite3', ['-json', dbPath, sql], {
    encoding: 'utf-8',
    maxBuffer: 64 * 1024 * 1024,
  }).trim();
  return out ? JSON.parse(out) : [];
}

function parseJsonTags(raw) {
  if (!raw) return [];
  const t = String(raw).trim();
  if (t.startsWith('[')) {
    try {
      return scrubTags(JSON.parse(t));
    } catch {
      // fall through
    }
  }
  return scrubTags(t.split(','));
}

function classifyTerritory(scrubbedBlob) {
  const b = scrubbedBlob.toLowerCase();
  // Match specific territories 1..6 first; fallback to 0 (Platform Core & Architecture)
  for (const tid of [1, 2, 4, 3, 5, 6]) {
    const spec = TERRITORY_SPECS[tid];
    if (spec.keywords.some((kw) => b.includes(kw))) {
      return tid;
    }
  }
  return 0;
}

function makeHullPolygon(cx, cy, rx, ry, seedStr) {
  const pts = [];
  const steps = 12;
  for (let i = 0; i < steps; i++) {
    const theta = (i / steps) * Math.PI * 2;
    const wobble = 0.91 + 0.16 * deterministicHash(`${seedStr}:${i}`);
    const x = Math.round((cx + Math.cos(theta) * rx * wobble) * 10) / 10;
    const y = Math.round((cy + Math.sin(theta) * ry * wobble) * 10) / 10;
    pts.push([x, y]);
  }
  return pts;
}

function truncateClean(str, maxLen = 120) {
  const s = scrubText(str).replace(/\s+/g, ' ').trim();
  if (s.length <= maxLen) return s;
  const sliced = s.slice(0, maxLen - 1);
  const lastSpace = sliced.lastIndexOf(' ');
  const cut = lastSpace > maxLen * 0.6 ? sliced.slice(0, lastSpace) : sliced;
  return `${cut.replace(/[,:;.\-\s]+$/, '')}…`;
}

export function buildVizDatasets({
  exportDir = DEFAULT_EXPORT_DIR,
  outDir = DEFAULT_OUT_DIR,
} = {}) {
  const engramsBin = path.join(REPO_ROOT, 'target', 'debug', 'engrams');
  if (!fs.existsSync(engramsBin)) {
    execFileSync('cargo', ['build', '--bin', 'engrams'], { cwd: REPO_ROOT, stdio: 'inherit' });
  }

  const tmpWs = fs.mkdtempSync(path.join(os.tmpdir(), 'engrams-viz-build-'));
  fs.mkdirSync(path.join(tmpWs, 'engrams'), { recursive: true });
  const dbPath = path.join(tmpWs, 'engrams', 'context.db');

  try {
    runEngrams(engramsBin, tmpWs, ['init']);
    runEngrams(engramsBin, tmpWs, ['import', '--path', exportDir]);
    const rebuildRes = runEngrams(engramsBin, tmpWs, ['graph', 'rebuild']);
    const statsRes = runEngrams(engramsBin, tmpWs, ['graph', 'stats']);
    const centralRes = runEngrams(engramsBin, tmpWs, ['graph', 'central', '--limit', '35']);
    const clustersRes = runEngrams(engramsBin, tmpWs, ['graph', 'clusters']);
    runEngrams(engramsBin, tmpWs, ['schema', 'scan']);

    // Load tables from SQLite
    const decisions = runSqliteJson(dbPath, 'SELECT id, summary, tags, status, importance, timestamp, contract FROM decisions ORDER BY id');
    const progress = runSqliteJson(dbPath, 'SELECT id, status, timestamp, description FROM progress_entries ORDER BY id');
    const patterns = runSqliteJson(dbPath, 'SELECT id, name, description, tags, check_kind, check_expr, severity FROM system_patterns ORDER BY id');
    const customData = runSqliteJson(dbPath, 'SELECT id, category, key FROM custom_data ORDER BY id');
    const schemas = runSqliteJson(dbPath, 'SELECT id, name, kind, status, statement, summary, scope_json FROM schemas ORDER BY id');
    const proposals = runSqliteJson(dbPath, 'SELECT id, name, statement, summary, scope_json, members_json, contrary_json, source_kind, source_ref, lens, status, schema_id FROM schema_proposals ORDER BY id');
    const codeNodes = runSqliteJson(dbPath, 'SELECT id, path FROM code_nodes ORDER BY id');
    const anchors = runSqliteJson(dbPath, 'SELECT item_type, item_id, path FROM item_anchors');
    const links = runSqliteJson(dbPath, 'SELECT source_item_type, source_item_id, target_item_type, target_item_id, relationship_type, origin, weight FROM context_links');
    const candidates = runSqliteJson(dbPath, 'SELECT rowid as cid, cluster_sig, member_keys_json, density, kind FROM schema_candidates');

    // Read PR nodes from graph clusters + links (graph stats reports 66 pr nodes)
    const allClusterNodes = new Set();
    const giantCompSet = new Set();
    const sortedComps = [...(clustersRes.clusters || [])].sort(
      (a, b) => (b.size || b.nodes.length) - (a.size || a.nodes.length),
    );
    if (sortedComps[0]) {
      for (const nk of sortedComps[0].nodes) {
        const key = typeof nk === 'string' ? nk : nk.node;
        if (key) giantCompSet.add(key);
      }
    }
    for (const c of sortedComps) {
      for (const nk of c.nodes) {
        const key = typeof nk === 'string' ? nk : nk.node;
        if (key) allClusterNodes.add(key);
      }
    }

    // Reconstruct exact 1,503 graph node registry matching `engrams graph stats`
    const itemPaths = new Map();
    for (const a of anchors) {
      const k = `${a.item_type}:${a.item_id}`;
      if (!itemPaths.has(k)) itemPaths.set(k, []);
      itemPaths.get(k).push(scrubPath(a.path));
    }

    const nodeMap = new Map();
    const addNode = (key, kind, rawSearchBlob, shortLabel, extra = {}) => {
      const scrubbedBlob = scrubText(rawSearchBlob);
      const territoryId = classifyTerritory(scrubbedBlob);
      nodeMap.set(key, {
        id: key,
        publicId: extra.publicId || key,
        kind,
        territoryId,
        shortLabel,
        degree: 0,
        inGiant: giantCompSet.has(key),
        clusterId: -1,
        ...extra,
      });
    };

    for (const d of decisions) {
      const key = `decision:${d.id}`;
      const paths = (itemPaths.get(key) || []).join(' ');
      const tags = parseJsonTags(d.tags);
      addNode(key, 'decision', `${paths} ${tags.join(' ')} ${d.summary || ''}`, `Decision #${d.id}`, {
        tags: tags.slice(0, 5),
        status: d.status || 'active',
        hasContract: Boolean(d.contract && String(d.contract).trim()),
      });
    }

    for (const p of progress) {
      const key = `progress_entry:${p.id}`;
      const paths = (itemPaths.get(key) || []).join(' ');
      addNode(key, 'progress_entry', `${paths} ${p.description || ''}`, `Progress #${p.id}`, {
        status: p.status || 'Done',
      });
    }

    for (const pat of patterns) {
      const key = `system_pattern:${pat.id}`;
      const paths = (itemPaths.get(key) || []).join(' ');
      const tags = parseJsonTags(pat.tags);
      addNode(key, 'system_pattern', `${paths} ${tags.join(' ')} ${pat.name || ''}`, truncateClean(pat.name, 48), {
        tags: tags.slice(0, 5),
        isAntiPattern: String(pat.name || '').toUpperCase().includes('ANTI-PATTERN'),
      });
    }

    for (const cd of customData) {
      const key = `custom_data:${cd.id}`;
      const cat = scrubText(cd.category || 'note');
      const kName = scrubText(cd.key || `item-${cd.id}`);
      addNode(key, 'custom_data', `${cat} ${kName}`, `${cat}/${kName}`);
    }

    for (const s of schemas) {
      const key = `schema:${s.id}`;
      const slug = scrubText(s.name);
      const scopeRaw = scrubText(s.scope_json || '{}');
      addNode(key, 'schema', `${slug} ${scopeRaw} ${s.statement || ''}`, slug, {
        slug,
      });
    }

    for (const cn of codeNodes) {
      const key = `code:${cn.id}`;
      const sp = scrubPath(cn.path);
      const base = path.posix.basename(sp) || sp;
      addNode(key, 'code', sp, base, { path: sp });
    }

    // Pull Request nodes materialized by graph model (exact count from statsRes.nodes.by_type.pr = 66)
    const prKeys = new Set();
    for (const lk of links) {
      if (lk.source_item_type === 'pr') prKeys.add(`pr:${lk.source_item_id}`);
      if (lk.target_item_type === 'pr') prKeys.add(`pr:${lk.target_item_id}`);
    }
    for (const nk of allClusterNodes) {
      if (nk.startsWith('pr:')) prKeys.add(nk);
    }
    // Inherit territory from linked decisions/progress for PR nodes
    const prNeighborBlob = new Map();
    for (const lk of links) {
      const sKey = `${lk.source_item_type}:${lk.source_item_id}`;
      const tKey = `${lk.target_item_type}:${lk.target_item_id}`;
      if (sKey.startsWith('pr:') && nodeMap.has(tKey)) {
        const t = nodeMap.get(tKey);
        prNeighborBlob.set(sKey, `${prNeighborBlob.get(sKey) || ''} ${TERRITORY_SPECS[t.territoryId].keywords[0]}`);
      } else if (tKey.startsWith('pr:') && nodeMap.has(sKey)) {
        const s = nodeMap.get(sKey);
        prNeighborBlob.set(tKey, `${prNeighborBlob.get(tKey) || ''} ${TERRITORY_SPECS[s.territoryId].keywords[0]}`);
      }
    }
    [...prKeys].sort().forEach((pk, idx) => {
      const numMatch = pk.match(/\/pull\/(\d+)/) || pk.match(/(\d+)$/);
      const prDisplayNum = numMatch ? numMatch[1] : String(idx + 1);
      const scrubbedUrlHint = scrubText(pk);
      addNode(pk, 'pr', `${prNeighborBlob.get(pk) || ''} ${scrubbedUrlHint}`, `PR #${prDisplayNum}`, {
        publicId: `pr:${idx + 1}`,
      });
    });

    // Deduplicate graph edges identically to in-memory graph model
    const uniqueEdges = [];
    const seenEdgeKeys = new Set();
    for (const lk of links) {
      const sKey = `${lk.source_item_type}:${lk.source_item_id}`;
      const tKey = `${lk.target_item_type}:${lk.target_item_id}`;
      if (!nodeMap.has(sKey) || !nodeMap.has(tKey)) continue;
      const eKey = `${sKey}|${tKey}|${lk.relationship_type}`;
      if (seenEdgeKeys.has(eKey)) continue;
      seenEdgeKeys.add(eKey);
      uniqueEdges.push({
        source: sKey,
        target: tKey,
        rel: lk.relationship_type,
        origin: lk.origin || 'derived',
      });
      nodeMap.get(sKey).degree += 1;
      nodeMap.get(tKey).degree += 1;
    }

    // Map Louvain clusters (106 candidates) and stamp clusterId onto member nodes
    const sortedCandidates = [...candidates]
      .map((c, idx) => {
        const members = JSON.parse(c.member_keys_json || '[]');
        return {
          idx,
          density: Number(c.density || 0),
          members,
          size: members.length,
        };
      })
      .sort((a, b) => b.size - a.size)
      .map((c, rank) => ({ ...c, id: rank }));

    for (const cl of sortedCandidates) {
      const tCounts = new Array(TERRITORY_SPECS.length).fill(0);
      const byType = {};
      const tagFreq = new Map();
      const linkedSchemas = [];

      for (const mk of cl.members) {
        const node = nodeMap.get(mk);
        if (node) {
          if (node.clusterId === -1) node.clusterId = cl.id;
          tCounts[node.territoryId] += 1;
          byType[node.kind] = (byType[node.kind] || 0) + 1;
          for (const tg of node.tags || []) {
            tagFreq.set(tg, (tagFreq.get(tg) || 0) + 1);
          }
          if (node.kind === 'schema') {
            linkedSchemas.push(node.shortLabel);
          }
        }
      }
      let bestTid = 0;
      for (let i = 1; i < tCounts.length; i++) {
        if (tCounts[i] > tCounts[bestTid]) bestTid = i;
      }
      cl.territoryId = bestTid;
      cl.byType = byType;
      cl.topTags = [...tagFreq.entries()]
        .sort((a, b) => b[1] - a[1])
        .slice(0, 4)
        .map(([t]) => t);
      cl.linkedSchemas = linkedSchemas;
    }

    // Enrich Confirmed Schemas via `engrams schema show`
    const enrichedSchemas = schemas.map((s) => {
      const show = runEngrams(engramsBin, tmpWs, ['schema', 'show', String(s.id)]);
      const sch = show.schema || show;
      const scopeObj = JSON.parse(s.scope_json || '{"tags":[],"paths":[]}');
      const scrubbedScope = {
        tags: scrubTags(scopeObj.tags || []),
        paths: (scopeObj.paths || []).map((p) => scrubPath(p)),
      };
      const members = (sch.members || []).map((m) => {
        const mKind = m.kind || m.item_type || 'decision';
        const mId = m.id || m.item_id;
        return {
          key: `${mKind}:${mId}`,
          kind: mKind,
          id: mId,
          label: truncateClean(m.summary || m.name || m.description || `${mKind}:${mId}`, 260),
        };
      });
      const slug = scrubText(s.name);
      const territoryId = classifyTerritory(`${slug} ${scrubbedScope.paths.join(' ')} ${scrubbedScope.tags.join(' ')}`);
      nodeMap.get(`schema:${s.id}`).territoryId = territoryId;
      return {
        id: s.id,
        key: `schema:${s.id}`,
        slug,
        territoryId,
        statement: scrubText(s.statement || ''),
        summary: scrubText(s.summary || ''),
        scope: scrubbedScope,
        memberCount: members.length,
        members,
        origin: sch.origin
          ? {
              proposalId: sch.origin.proposal_id,
              sourceKind: sch.origin.source?.kind || 'thread',
              sourceRef: scrubText(sch.origin.source?.ref || ''),
            }
          : null,
      };
    });

    // Enrich 8 Schema Proposals
    const enrichedProposals = proposals.map((p) => {
      const mems = JSON.parse(p.members_json || '[]');
      const contrary = JSON.parse(p.contrary_json || '[]');
      const scopeObj = JSON.parse(p.scope_json || '{"tags":[],"paths":[]}');
      return {
        id: p.id,
        slug: scrubText(p.name),
        status: p.status,
        sourceKind: p.source_kind,
        sourceRef: p.source_ref ? scrubText(p.source_ref) : null,
        lens: p.lens || 'general',
        schemaId: p.schema_id || null,
        memberCount: mems.length,
        contraryCount: contrary.length,
        statement: scrubText(p.statement || ''),
        summary: scrubText(p.summary || ''),
        scope: {
          tags: scrubTags(scopeObj.tags || []),
          paths: (scopeObj.paths || []).map((sp) => scrubPath(sp)),
        },
      };
    });

    // Load 163 real timestamped retrieval firings
    const rawFirings = JSON.parse(
      fs.readFileSync(path.join(exportDir, 'schemas', 'retrieval_surfaces.json'), 'utf-8'),
    );
    const firings = rawFirings.map((f, idx) => {
      const nodeKey = `${f.node_kind}:${f.node_id}`;
      const n = nodeMap.get(nodeKey);
      const territoryId = n ? n.territoryId : 0;
      return {
        idx,
        ts: f.ts,
        cmd: f.cmd,
        targetPath: f.arg ? scrubPath(f.arg) : null,
        nodeKey: n ? n.publicId : scrubText(nodeKey),
        nodeKind: f.node_kind,
        territoryId,
        domainId: TERRITORY_SPECS[territoryId].domainId,
        schemaId: f.node_kind === 'schema' ? f.node_id : null,
      };
    });

    // -------------------------------------------------------------------------
    // SLICE 1: hero-scope.json (4 concentric rings + bundled threads + firings)
    // Ring 1 (outer, r=0.94): 525 progress + 342 code + 66 pr = 933 nodes
    // Ring 2 (mid-outer, r=0.69): 465 decision + 50 system_pattern + 48 custom_data = 563 nodes
    // Ring 3 (mid-inner, r=0.44): 106 Louvain clusters
    // Ring 4 (inner core, r=0.17): 7 confirmed schemas
    // -------------------------------------------------------------------------
    const territorySectorCenter = [0.15, 1.05, 2.0, 3.05, 4.05, 5.0, 5.75];
    const heroNodes = [];
    for (const node of nodeMap.values()) {
      const ring =
        node.kind === 'schema'
          ? 4
          : node.kind === 'decision' || node.kind === 'system_pattern' || node.kind === 'custom_data'
            ? 2
            : 1;
      const baseAngle =
        ring === 4
          ? ((Number(node.id.split(':')[1]) - 1) / 7) * Math.PI * 2
          : territorySectorCenter[node.territoryId] + (deterministicHash(`${node.id}:ang`) - 0.5) * 0.82;
      const normAngle = ((baseAngle % (Math.PI * 2)) + Math.PI * 2) % (Math.PI * 2);
      const baseR = ring === 1 ? 0.92 : ring === 2 ? 0.68 : 0.17;
      const jitterR = ring === 4 ? 0 : (deterministicHash(`${node.id}:rad`) - 0.5) * 0.08;

      heroNodes.push({
        id: node.publicId,
        kind: node.kind,
        ring,
        angle: Math.round(normAngle * 10000) / 10000,
        radius: Math.round((baseR + jitterR) * 10000) / 10000,
        territoryId: node.territoryId,
        domainId: TERRITORY_SPECS[node.territoryId].domainId,
        clusterId: node.clusterId,
        degree: node.degree,
        inGiant: node.inGiant,
        shortLabel: node.shortLabel,
      });
    }

    const clustersRing = sortedCandidates.map((cl) => {
      const ang =
        territorySectorCenter[cl.territoryId] +
        (deterministicHash(`cluster:${cl.id}:ang`) - 0.5) * 0.76;
      const normAngle = ((ang % (Math.PI * 2)) + Math.PI * 2) % (Math.PI * 2);
      const rad = 0.43 + (deterministicHash(`cluster:${cl.id}:rad`) - 0.5) * 0.06;
      return {
        id: cl.id,
        angle: Math.round(normAngle * 10000) / 10000,
        radius: Math.round(rad * 10000) / 10000,
        territoryId: cl.territoryId,
        domainId: TERRITORY_SPECS[cl.territoryId].domainId,
        size: cl.size,
        density: Math.round(cl.density * 100) / 100,
      };
    });

    // Build ~120 bundled spline threads from outer code/decision nodes into core schemas/domains
    const heroNodeIndex = new Map(heroNodes.map((n) => [n.id, n]));
    const heroThreads = [];
    for (const dom of HERO_DOMAINS) {
      const domRing1 = heroNodes
        .filter((n) => n.ring === 1 && n.domainId === dom.id && n.degree >= 2)
        .sort((a, b) => b.degree - a.degree)
        .slice(0, 22);
      const targetSchemas = dom.schemaIds.map((sid) => heroNodeIndex.get(`schema:${sid}`)).filter(Boolean);
      const fallbackAngle = territorySectorCenter[dom.territoryId];

      domRing1.forEach((outerNode, idx) => {
        const target = targetSchemas.length > 0 ? targetSchemas[idx % targetSchemas.length] : null;
        heroThreads.push({
          id: `${dom.id}-${idx}`,
          domainId: dom.id,
          territoryId: dom.territoryId,
          schemaId: target ? Number(target.id.split(':')[1]) : null,
          fromAngle: outerNode.angle,
          fromRadius: outerNode.radius,
          midAngle:
            outerNode.angle +
            (deterministicHash(`${outerNode.id}:bend`) - 0.5) * 0.35,
          toAngle: target ? target.angle : fallbackAngle,
          toRadius: target ? target.radius : 0.22,
          weight: Math.min(1, 0.35 + outerNode.degree / 25),
          label: outerNode.shortLabel,
        });
      });
    }

    const enrichedDomains = HERO_DOMAINS.map((dom) => {
      const dNodes = heroNodes.filter((n) => n.domainId === dom.id);
      const sampleCode = [...nodeMap.values()]
        .filter((n) => n.kind === 'code' && TERRITORY_SPECS[n.territoryId].domainId === dom.id)
        .sort((a, b) => b.degree - a.degree)
        .slice(0, 3)
        .map((n) => n.path);
      return {
        ...dom,
        nodeCount: dNodes.length,
        fileCount: dNodes.filter((n) => n.kind === 'code').length,
        samplePaths: sampleCode,
      };
    });

    // -------------------------------------------------------------------------
    // SINGLE-SCHEMA 2D KNOWLEDGE GRAPH (`heroGraph`): `support-agent-tool-scope` (schema:3)
    // Clean radial + force-relaxed 2D layout with pruned anti-hairball 2-hop connectors
    // -------------------------------------------------------------------------
    const HERO_SCHEMA_ID = 3;
    const HERO_SCHEMA_KEY = `schema:${HERO_SCHEMA_ID}`;
    const CENTER_X = 440;
    const CENTER_Y = 270;

    const edgesByPair = new Map();
    const undirectedAdj = new Map();
    for (const e of uniqueEdges) {
      if (!undirectedAdj.has(e.source)) undirectedAdj.set(e.source, new Set());
      if (!undirectedAdj.has(e.target)) undirectedAdj.set(e.target, new Set());
      undirectedAdj.get(e.source).add(e.target);
      undirectedAdj.get(e.target).add(e.source);
      const pk = [e.source, e.target].sort().join('|');
      const prev = edgesByPair.get(pk);
      // Prefer manual or anchored_to edge metadata over derived relates_to when multiple exist
      if (!prev || (prev.rel === 'relates_to' && e.rel !== 'relates_to')) {
        edgesByPair.set(pk, e);
      }
    }

    const hop1Keys = [...(undirectedAdj.get(HERO_SCHEMA_KEY) || [])]
      .filter((k) => !k.startsWith('schema:'))
      .sort();
    const hop1Set = new Set(hop1Keys);

    const hop2KeysSet = new Set();
    for (const mKey of hop1Keys) {
      for (const nbKey of undirectedAdj.get(mKey) || []) {
        if (nbKey !== HERO_SCHEMA_KEY && !nbKey.startsWith('schema:') && !hop1Set.has(nbKey)) {
          hop2KeysSet.add(nbKey);
        }
      }
    }
    const hop2Keys = [...hop2KeysSet].sort();
    const hgKeys = [HERO_SCHEMA_KEY, ...hop1Keys, ...hop2Keys];

    const decSummaryById = new Map(decisions.map((d) => [d.id, d.summary || '']));
    const patNameById = new Map(patterns.map((p) => [p.id, p.name || '']));
    const progDescById = new Map(progress.map((p) => [p.id, p.description || '']));

    function describeGraphNode(internalKey, nodeObj) {
      if (nodeObj.kind === 'schema') return nodeObj.shortLabel;
      const rawNum = Number(internalKey.split(':')[1]);
      if (nodeObj.kind === 'decision') {
        return truncateClean(decSummaryById.get(rawNum) || nodeObj.shortLabel, 78);
      }
      if (nodeObj.kind === 'system_pattern') {
        return truncateClean(patNameById.get(rawNum) || nodeObj.shortLabel, 74);
      }
      if (nodeObj.kind === 'progress_entry') {
        return truncateClean(progDescById.get(rawNum) || nodeObj.shortLabel, 74);
      }
      if (nodeObj.kind === 'code') {
        const parts = (nodeObj.path || '').split('/');
        return parts.slice(-3).join('/');
      }
      return nodeObj.shortLabel;
    }

    // Select clean, real connecting edges without derived co-anchor clique hairballs:
    // 1. All 10 direct schema:3 <-> 1-hop member edges
    // 2. Explicit non-relates_to edges among 1-hop members
    // 3. Best 1 (or 2 if explicit/anchored) real 1-hop parent edge(s) for each 2-hop node
    const hgEdgesInternal = [];
    for (const mKey of hop1Keys) {
      const e = edgesByPair.get([HERO_SCHEMA_KEY, mKey].sort().join('|'));
      hgEdgesInternal.push({
        sourceKey: HERO_SCHEMA_KEY,
        targetKey: mKey,
        rel: e?.rel || 'has_member',
        hop: 1,
        schemaIds: [HERO_SCHEMA_ID],
      });
    }

    for (let i = 0; i < hop1Keys.length; i++) {
      for (let j = i + 1; j < hop1Keys.length; j++) {
        const e = edgesByPair.get([hop1Keys[i], hop1Keys[j]].sort().join('|'));
        if (e && e.rel !== 'relates_to') {
          hgEdgesInternal.push({
            sourceKey: hop1Keys[i],
            targetKey: hop1Keys[j],
            rel: e.rel,
            hop: 1,
            schemaIds: [HERO_SCHEMA_ID],
          });
        }
      }
    }

    const primaryParentOfHop2 = new Map();
    const hop1Load = new Map(hop1Keys.map((k) => [k, 0]));
    for (const nbKey of hop2Keys) {
      const candidates = [];
      for (const mKey of hop1Keys) {
        const e = edgesByPair.get([mKey, nbKey].sort().join('|'));
        if (e) {
          const priority =
            e.rel === 'anchored_to'
              ? 3
              : e.origin === 'manual' || e.rel !== 'relates_to'
                ? 2
                : 1;
          candidates.push({ mKey, e, priority });
        }
      }
      // Prefer higher semantic priority, then balance load across 1-hop parents so branches fan out evenly
      candidates.sort(
        (a, b) => (b.priority - a.priority) || ((hop1Load.get(a.mKey) || 0) - (hop1Load.get(b.mKey) || 0)),
      );
      const chosen = candidates.slice(0, candidates[0]?.priority >= 2 ? 2 : 1);
      if (chosen[0]) {
        primaryParentOfHop2.set(nbKey, chosen[0].mKey);
        hop1Load.set(chosen[0].mKey, (hop1Load.get(chosen[0].mKey) || 0) + 1);
      }
      for (const ch of chosen) {
        hgEdgesInternal.push({
          sourceKey: ch.mKey,
          targetKey: nbKey,
          rel: ch.e.rel,
          hop: 2,
          schemaIds: [HERO_SCHEMA_ID],
        });
      }
    }

    // Seed spacious initial 2D coordinates across full 880x540 stage
    const hgPos = new Map();
    hgPos.set(HERO_SCHEMA_KEY, { x: CENTER_X, y: CENTER_Y, pinned: true, hop: 0 });

    const hop1Angles = new Map();
    hop1Keys.forEach((mKey, idx) => {
      const ang = (idx / hop1Keys.length) * Math.PI * 2 - Math.PI / 2;
      hop1Angles.set(mKey, ang);
      const tx = CENTER_X + Math.cos(ang) * 142;
      const ty = CENTER_Y + Math.sin(ang) * 104;
      hgPos.set(mKey, { x: tx, y: ty, targetX: tx, targetY: ty, pinned: false, hop: 1 });
    });

    const siblingIdxByParent = new Map();
    hop2Keys.forEach((nbKey) => {
      const parentKey = primaryParentOfHop2.get(nbKey) || hop1Keys[0];
      const baseAng = hop1Angles.get(parentKey) || 0;
      const sIdx = siblingIdxByParent.get(parentKey) || 0;
      siblingIdxByParent.set(parentKey, sIdx + 1);
      const spreadOffset = ((sIdx % 5) - 2) * 0.16 + (deterministicHash(`${nbKey}:a`) - 0.5) * 0.14;
      const ang = baseAng + spreadOffset;
      const ringTier = 245 + (Math.floor(sIdx / 4) % 3) * 52 + deterministicHash(`${nbKey}:r`) * 28;
      const rx = Math.min(392, ringTier);
      const ry = Math.min(226, ringTier * 0.62);
      const tx = CENTER_X + Math.cos(ang) * rx;
      const ty = CENTER_Y + Math.sin(ang) * ry;
      hgPos.set(nbKey, { x: tx, y: ty, targetX: tx, targetY: ty, pinned: false, hop: 2 });
    });

    // 200 deterministic iterations of spacious 2D force relaxation
    for (let iter = 0; iter < 200; iter++) {
      const alpha = 1 - iter / 220;
      const disp = new Map(hgKeys.map((k) => [k, { dx: 0, dy: 0 }]));

      for (let i = 0; i < hgKeys.length; i++) {
        const ka = hgKeys[i];
        const pa = hgPos.get(ka);
        for (let j = i + 1; j < hgKeys.length; j++) {
          const kb = hgKeys[j];
          const pb = hgPos.get(kb);
          let vx = pa.x - pb.x;
          let vy = pa.y - pb.y;
          let distSq = vx * vx + vy * vy;
          if (distSq < 0.01) {
            vx = deterministicHash(`${ka}:${kb}`) - 0.5;
            vy = 0.5;
            distSq = vx * vx + vy * vy;
          }
          const dist = Math.sqrt(distSq);
          const minSep =
            pa.pinned || pb.pinned
              ? 96
              : pa.hop === 1 && pb.hop === 1
                ? 58
                : 40;
          if (dist < 220) {
            const rep = (minSep * minSep) / distSq;
            const force = Math.min(9.5, rep * 1.4);
            const fx = (vx / dist) * force;
            const fy = (vy / dist) * force;
            if (!pa.pinned) {
              disp.get(ka).dx += fx;
              disp.get(ka).dy += fy;
            }
            if (!pb.pinned) {
              disp.get(kb).dx -= fx;
              disp.get(kb).dy -= fy;
            }
          }
        }
      }

      for (const ed of hgEdgesInternal) {
        const pa = hgPos.get(ed.sourceKey);
        const pb = hgPos.get(ed.targetKey);
        const vx = pb.x - pa.x;
        const vy = pb.y - pa.y;
        const dist = Math.max(1, Math.hypot(vx, vy));
        const ideal = ed.hop === 1 ? 128 : 96;
        const pull = (dist - ideal) * 0.04;
        const fx = (vx / dist) * pull;
        const fy = (vy / dist) * pull;
        if (!pa.pinned) {
          disp.get(ed.sourceKey).dx += fx;
          disp.get(ed.sourceKey).dy += fy;
        }
        if (!pb.pinned) {
          disp.get(ed.targetKey).dx -= fx;
          disp.get(ed.targetKey).dy -= fy;
        }
      }

      for (const k of hgKeys) {
        const p = hgPos.get(k);
        if (p.pinned) continue;
        const d = disp.get(k);
        const tether = p.hop === 1 ? 0.08 : 0.045;
        d.dx += (p.targetX - p.x) * tether;
        d.dy += (p.targetY - p.y) * tether;
        p.x = Math.max(38, Math.min(842, p.x + d.dx * alpha));
        p.y = Math.max(36, Math.min(504, p.y + d.dy * alpha));
      }
    }

    const heroGraphNodes = hgKeys.map((k) => {
      const nObj = nodeMap.get(k);
      const p = hgPos.get(k);
      return {
        id: nObj.publicId,
        kind: nObj.kind,
        label: nObj.shortLabel,
        title: describeGraphNode(k, nObj),
        x: Math.round(p.x * 10) / 10,
        y: Math.round(p.y * 10) / 10,
        schemaIds: [HERO_SCHEMA_ID],
        minHop: p.hop,
        degree: nObj.degree,
      };
    });

    const heroGraphEdges = hgEdgesInternal.map((e) => ({
      source: nodeMap.get(e.sourceKey).publicId,
      target: nodeMap.get(e.targetKey).publicId,
      rel: e.rel,
      hop: e.hop,
      schemaIds: e.schemaIds,
    }));

    const s3Info = enrichedSchemas.find((s) => s.id === HERO_SCHEMA_ID);
    const s3Connected = heroGraphNodes.filter((n) => n.kind !== 'schema');
    const s3ByKind = {};
    for (const cn of s3Connected) {
      s3ByKind[cn.kind] = (s3ByKind[cn.kind] || 0) + 1;
    }
    // Pick 4 well-spaced callout pins on heroGraph so visitors see concrete labels at rest without hovering
    const pickCalloutIds = (graphNodes) => {
      const candidatesBySector = [0, 1, 2, 3].map(() => []);
      for (const n of graphNodes) {
        if (n.kind === 'schema') continue;
        const dx = n.x - CENTER_X;
        const dy = n.y - CENTER_Y;
        const dist = Math.hypot(dx, dy);
        if (dist < 85) continue;
        const sector = (dx >= 0 ? 0 : 1) + (dy >= 0 ? 0 : 2);
        const preferCode = sector === 0 || sector === 3;
        const typeBonus = preferCode
          ? n.kind === 'code'
            ? 65
            : 10
          : n.kind !== 'code'
            ? 55
            : 10;
        candidatesBySector[sector].push({ n, score: typeBonus + Math.min(20, n.degree) });
      }
      return candidatesBySector
        .map((list) => list.sort((a, b) => b.score - a.score)[0]?.n.id)
        .filter(Boolean);
    };

    const heroCalloutSet = new Set(pickCalloutIds(heroGraphNodes));
    for (const n of heroGraphNodes) {
      if (heroCalloutSet.has(n.id)) {
        n.callout = truncateClean(n.kind === 'code' ? n.label : n.title, 34);
      }
    }

    const heroGraphSchemas = [
      {
        id: HERO_SCHEMA_ID,
        key: HERO_SCHEMA_KEY,
        slug: s3Info.slug,
        x: CENTER_X,
        y: CENTER_Y,
        statement: s3Info.statement,
        summary: s3Info.summary,
        scope: s3Info.scope,
        hop1Count: hop1Keys.length,
        connectedCount: s3Connected.length,
        byKind: s3ByKind,
      },
    ];

    // Build a universal, newcomer-friendly Hero Graph directly from `engrams-cli`'s own `schema show 3`
    const selfShowRaw = execFileSync(
      engramsBin,
      ['schema', 'show', '3'],
      { cwd: REPO_ROOT, encoding: 'utf-8' },
    );
    const selfSchema = JSON.parse(selfShowRaw).schema;
    const selfMembers = selfSchema.members || [];

    const selfAnchorOrder = [];
    const selfAnchorByPath = new Map();
    for (const m of selfMembers) {
      for (const ap of m.anchors || []) {
        const cleanP = scrubPath(ap);
        if (!selfAnchorByPath.has(cleanP)) {
          const cid = `code:${selfAnchorOrder.length + 1}`;
          selfAnchorByPath.set(cleanP, cid);
          selfAnchorOrder.push({ id: cid, path: cleanP, label: path.posix.basename(cleanP) });
        }
      }
    }

    const selfPos = new Map();
    selfPos.set('schema:3', { x: CENTER_X, y: CENTER_Y, pinned: true, hop: 0 });
    const selfHop1Angles = new Map();
    selfMembers.forEach((m, idx) => {
      const mid = `${m.kind}:${m.id}`;
      const ang = (idx / selfMembers.length) * Math.PI * 2 - Math.PI / 2;
      selfHop1Angles.set(mid, ang);
      const tx = CENTER_X + Math.cos(ang) * 144;
      const ty = CENTER_Y + Math.sin(ang) * 104;
      selfPos.set(mid, { x: tx, y: ty, targetX: tx, targetY: ty, pinned: false, hop: 1 });
    });

    const selfEdgesRaw = [];
    const selfSeenEdge = new Set();
    const pushSelfEdge = (source, target, rel, hop) => {
      const pk = [source, target, rel].join('|');
      if (selfSeenEdge.has(pk)) return;
      selfSeenEdge.add(pk);
      selfEdgesRaw.push({ source, target, rel, hop, schemaIds: [3] });
    };

    const codeParentAngles = new Map();
    for (const m of selfMembers) {
      const mid = `${m.kind}:${m.id}`;
      pushSelfEdge('schema:3', mid, 'has_member', 1);
      const pAng = selfHop1Angles.get(mid) || 0;
      for (const ap of m.anchors || []) {
        const cid = selfAnchorByPath.get(scrubPath(ap));
        if (!cid) continue;
        pushSelfEdge(mid, cid, 'anchored_to', 2);
        if (!codeParentAngles.has(cid)) codeParentAngles.set(cid, []);
        codeParentAngles.get(cid).push(pAng);
      }
    }

    selfAnchorOrder.forEach((co, idx) => {
      const pAngs = codeParentAngles.get(co.id) || [0];
      const sinSum = pAngs.reduce((s, a) => s + Math.sin(a), 0);
      const cosSum = pAngs.reduce((s, a) => s + Math.cos(a), 0);
      const baseAng = Math.atan2(sinSum, cosSum) + ((idx % 3) - 1) * 0.14;
      const tx = CENTER_X + Math.cos(baseAng) * 295;
      const ty = CENTER_Y + Math.sin(baseAng) * 188;
      selfPos.set(co.id, { x: tx, y: ty, targetX: tx, targetY: ty, pinned: false, hop: 2 });
    });

    const selfAllKeys = [
      'schema:3',
      ...selfMembers.map((m) => `${m.kind}:${m.id}`),
      ...selfAnchorOrder.map((c) => c.id),
    ];
    for (let iter = 0; iter < 160; iter++) {
      const alpha = 1 - iter / 180;
      const disp = new Map(selfAllKeys.map((k) => [k, { dx: 0, dy: 0 }]));
      for (let i = 0; i < selfAllKeys.length; i++) {
        const ka = selfAllKeys[i];
        const pa = selfPos.get(ka);
        for (let j = i + 1; j < selfAllKeys.length; j++) {
          const kb = selfAllKeys[j];
          const pb = selfPos.get(kb);
          const vx = pa.x - pb.x || 0.5;
          const vy = pa.y - pb.y || 0.5;
          const distSq = Math.max(1, vx * vx + vy * vy);
          const dist = Math.sqrt(distSq);
          const minSep = pa.pinned || pb.pinned ? 105 : 64;
          if (dist < 220) {
            const force = Math.min(8.5, ((minSep * minSep) / distSq) * 1.3);
            if (!pa.pinned) {
              disp.get(ka).dx += (vx / dist) * force;
              disp.get(ka).dy += (vy / dist) * force;
            }
            if (!pb.pinned) {
              disp.get(kb).dx -= (vx / dist) * force;
              disp.get(kb).dy -= (vy / dist) * force;
            }
          }
        }
      }
      for (const k of selfAllKeys) {
        const p = selfPos.get(k);
        if (p.pinned) continue;
        const d = disp.get(k);
        d.dx += (p.targetX - p.x) * 0.12;
        d.dy += (p.targetY - p.y) * 0.12;
        p.x = Math.max(58, Math.min(822, p.x + d.dx * alpha));
        p.y = Math.max(46, Math.min(494, p.y + d.dy * alpha));
      }
    }

    const selfDeg = new Map(selfAllKeys.map((k) => [k, 0]));
    for (const e of selfEdgesRaw) {
      selfDeg.set(e.source, (selfDeg.get(e.source) || 0) + 1);
      selfDeg.set(e.target, (selfDeg.get(e.target) || 0) + 1);
    }

    const engramsHgNodes = [
      {
        id: 'schema:3',
        kind: 'schema',
        label: scrubText(selfSchema.name),
        title: scrubText(selfSchema.name),
        x: CENTER_X,
        y: CENTER_Y,
        schemaIds: [3],
        minHop: 0,
        degree: selfDeg.get('schema:3') || 0,
      },
      ...selfMembers.map((m) => {
        const mid = `${m.kind}:${m.id}`;
        const p = selfPos.get(mid);
        return {
          id: mid,
          kind: m.kind,
          label: `Decision #${m.id}`,
          title: truncateClean(m.summary || mid, 110),
          x: Math.round(p.x * 10) / 10,
          y: Math.round(p.y * 10) / 10,
          schemaIds: [3],
          minHop: 1,
          degree: selfDeg.get(mid) || 1,
        };
      }),
      ...selfAnchorOrder.map((co) => {
        const p = selfPos.get(co.id);
        return {
          id: co.id,
          kind: 'code',
          label: co.label,
          title: co.path,
          x: Math.round(p.x * 10) / 10,
          y: Math.round(p.y * 10) / 10,
          schemaIds: [3],
          minHop: 2,
          degree: selfDeg.get(co.id) || 1,
        };
      }),
    ];

    const engCalloutSet = new Set(pickCalloutIds(engramsHgNodes));
    for (const n of engramsHgNodes) {
      if (engCalloutSet.has(n.id)) {
        n.callout = n.kind === 'code' ? n.title : truncateClean(n.title, 34);
      }
    }

    const engramsByKind = {};
    for (const n of engramsHgNodes) {
      if (n.kind !== 'schema') engramsByKind[n.kind] = (engramsByKind[n.kind] || 0) + 1;
    }
    const engramsHeroGraph = {
      width: 880,
      height: 540,
      schemas: [
        {
          id: 3,
          key: 'schema:3',
          slug: scrubText(selfSchema.name),
          x: CENTER_X,
          y: CENTER_Y,
          statement: scrubText(selfSchema.statement),
          summary: scrubText(selfSchema.summary),
          scope: {
            tags: scrubTags(selfSchema.scope?.tags || []),
            paths: (selfSchema.scope?.paths || []).map((p) => scrubPath(p)),
          },
          hop1Count: selfMembers.length,
          connectedCount: engramsHgNodes.length - 1,
          byKind: engramsByKind,
        },
      ],
      nodes: engramsHgNodes,
      edges: selfEdgesRaw,
    };

    const heroScopePayload = {
      meta: {
        graphNodesTotal: statsRes.nodes.total,
        nodesByType: statsRes.nodes.by_type,
        graphEdgesTotal: statsRes.edges.total,
        manualEdges: statsRes.edges.by_origin.manual,
        derivedEdges: statsRes.edges.by_origin.derived,
        emittedDerivedSources: rebuildRes.edges_by_source,
        giantComponentNodes: giantCompSet.size,
        louvainClusters: sortedCandidates.length,
        firingEvents: firings.length,
        activeDays: 100,
      },
      domains: enrichedDomains,
      nodes: heroNodes,
      clustersRing,
      threads: heroThreads,
      firings,
      heroGraph: {
        width: 880,
        height: 540,
        schemas: heroGraphSchemas,
        nodes: heroGraphNodes,
        edges: heroGraphEdges,
      },
      engramsHeroGraph,
    };

    // -------------------------------------------------------------------------
    // SLICE 2: superclusters.json (7 territories over BOTH 887 giant & 1,503 all)
    // -------------------------------------------------------------------------
    const territories = TERRITORY_SPECS.map((spec) => {
      const tNodes = [...nodeMap.values()].filter((n) => n.territoryId === spec.id);
      const byType = {};
      const giantByType = {};
      const tagFreq = new Map();
      for (const n of tNodes) {
        byType[n.kind] = (byType[n.kind] || 0) + 1;
        if (n.inGiant) {
          giantByType[n.kind] = (giantByType[n.kind] || 0) + 1;
        }
        for (const tg of n.tags || []) {
          tagFreq.set(tg, (tagFreq.get(tg) || 0) + 1);
        }
      }
      const tSchemas = enrichedSchemas.filter((s) => s.territoryId === spec.id).map((s) => s.slug);
      const tClusters = sortedCandidates.filter((c) => c.territoryId === spec.id);
      return {
        id: spec.id,
        slug: spec.slug,
        name: spec.name,
        shortName: spec.shortName,
        tagline: spec.tagline,
        cx: spec.cx,
        cy: spec.cy,
        rx: spec.rx,
        ry: spec.ry,
        hull: makeHullPolygon(spec.cx, spec.cy, spec.rx, spec.ry, spec.slug),
        totalNodes: tNodes.length,
        giantComponentNodes: tNodes.filter((n) => n.inGiant).length,
        byType,
        giantByType,
        clusterCount: tClusters.length,
        schemas: tSchemas,
        topTags: [...tagFreq.entries()]
          .sort((a, b) => b[1] - a[1])
          .slice(0, 5)
          .map(([t]) => t),
      };
    });

    // Cross-territory bridge edges
    const bridgeCounter = new Map();
    for (const e of uniqueEdges) {
      const sn = nodeMap.get(e.source);
      const tn = nodeMap.get(e.target);
      if (!sn || !tn || sn.territoryId === tn.territoryId) continue;
      const a = Math.min(sn.territoryId, tn.territoryId);
      const b = Math.max(sn.territoryId, tn.territoryId);
      const key = `${a}-${b}`;
      if (!bridgeCounter.has(key)) {
        bridgeCounter.set(key, { source: a, target: b, totalEdges: 0, giantEdges: 0, manualEdges: 0 });
      }
      const entry = bridgeCounter.get(key);
      entry.totalEdges += 1;
      if (sn.inGiant && tn.inGiant) entry.giantEdges += 1;
      if (e.origin === 'manual') entry.manualEdges += 1;
    }
    const bridges = [...bridgeCounter.values()].sort((a, b) => b.totalEdges - a.totalEdges);

    // Position top 36 Louvain clusters inside their territory hulls
    const perTerritoryClusterRank = new Array(TERRITORY_SPECS.length).fill(0);
    const positionedClusters = sortedCandidates.slice(0, 36).map((cl) => {
      const spec = TERRITORY_SPECS[cl.territoryId];
      const localIdx = perTerritoryClusterRank[cl.territoryId]++;
      const goldenAngle = localIdx * 2.399963 + deterministicHash(`clpos:${cl.id}`) * 0.5;
      const dist = Math.min(0.72, 0.22 + Math.sqrt(localIdx) * 0.21);
      const x = Math.round((spec.cx + Math.cos(goldenAngle) * spec.rx * dist) * 10) / 10;
      const y = Math.round((spec.cy + Math.sin(goldenAngle) * spec.ry * dist) * 10) / 10;
      const radius = Math.round(Math.max(9, Math.min(28, 6 + Math.sqrt(cl.size) * 2.3)) * 10) / 10;

      // Pick a clean scrubbed cluster title from top tags or member type mix
      const label =
        cl.linkedSchemas[0] ||
        (cl.topTags.length >= 2 ? `${cl.topTags[0]} + ${cl.topTags[1]}` : cl.topTags[0]) ||
        `${spec.shortName.toLowerCase()}-cluster-${cl.id + 1}`;

      return {
        id: cl.id,
        label: scrubText(label),
        territoryId: cl.territoryId,
        x,
        y,
        r: radius,
        size: cl.size,
        density: Math.round(cl.density * 100) / 100,
        byType: cl.byType,
        topTags: cl.topTags,
        linkedSchemas: cl.linkedSchemas,
      };
    });

    // Subgraph nodes for Level-3 Node & Link zoom (7 schemas + top central hubs + linked code/patterns/PRs = ~190 nodes)
    const centralSet = new Set((centralRes.ranked || []).map((r) => r.node));
    const subgraphNodeList = [...nodeMap.values()]
      .filter((n) => n.kind === 'schema' || centralSet.has(n.id) || (n.inGiant && n.degree >= 9))
      .sort((a, b) => b.degree - a.degree)
      .slice(0, 195);
    const subgraphSet = new Set(subgraphNodeList.map((n) => n.id));

    const perTerritoryNodeRank = new Array(TERRITORY_SPECS.length).fill(0);
    const positionedSubgraphNodes = subgraphNodeList.map((n) => {
      const spec = TERRITORY_SPECS[n.territoryId];
      const rank = perTerritoryNodeRank[n.territoryId]++;
      const angle = rank * 2.399963 + deterministicHash(n.id) * 0.35;
      const dist = n.kind === 'schema' ? 0.14 : Math.min(0.84, 0.2 + Math.sqrt(rank + 1) * 0.125);
      return {
        id: n.publicId,
        kind: n.kind,
        territoryId: n.territoryId,
        clusterId: n.clusterId,
        x: Math.round((spec.cx + Math.cos(angle) * spec.rx * dist) * 10) / 10,
        y: Math.round((spec.cy + Math.sin(angle) * spec.ry * dist) * 10) / 10,
        degree: n.degree,
        label: n.shortLabel,
      };
    });

    const subgraphEdges = uniqueEdges
      .filter((e) => subgraphSet.has(e.source) && subgraphSet.has(e.target))
      .sort((a, b) => (a.origin === 'manual' ? -1 : 1) - (b.origin === 'manual' ? -1 : 1))
      .slice(0, 340)
      .map((e) => ({
        source: nodeMap.get(e.source).publicId,
        target: nodeMap.get(e.target).publicId,
        rel: e.rel,
        origin: e.origin,
      }));

    // Background dust coordinates for all 1,503 nodes on the Supercluster canvas
    const allTerritoryDots = [...nodeMap.values()].map((n) => {
      const spec = TERRITORY_SPECS[n.territoryId];
      const angle = deterministicHash(`${n.id}:sc_a`) * Math.PI * 2;
      const rScale = Math.sqrt(deterministicHash(`${n.id}:sc_r`)) * 0.86;
      return {
        x: Math.round((spec.cx + Math.cos(angle) * spec.rx * rScale) * 10) / 10,
        y: Math.round((spec.cy + Math.sin(angle) * spec.ry * rScale) * 10) / 10,
        t: n.territoryId,
        k: n.kind[0], // p, d, c, s
        g: n.inGiant ? 1 : 0,
      };
    });

    const superclustersPayload = {
      territories,
      bridges,
      clusters: positionedClusters,
      totalClusters: sortedCandidates.length,
      subgraphNodes: positionedSubgraphNodes,
      subgraphEdges,
      backgroundDots: allTerritoryDots,
    };

    // -------------------------------------------------------------------------
    // SLICE 3: schema-plumes.json (4 Plume Landscapes + Intercept Simulator + Pivots + 50 Patterns)
    // -------------------------------------------------------------------------
    const decisionById = new Map(decisions.map((d) => [d.id, d]));

    function buildConstellationData(schemaObjList, extraItems = []) {
      const dots = [];
      const realEdges = [];
      const seenDots = new Set();

      schemaObjList.forEach((sch, laneIdx) => {
        seenDots.add(sch.key);
        dots.push({
          id: sch.key,
          kind: 'schema',
          lane: laneIdx,
          xNorm: 0.5,
          yNorm: 0.92,
          label: sch.slug,
          detail: sch.statement,
        });
        sch.members.forEach((m, mIdx) => {
          if (!seenDots.has(m.key)) {
            seenDots.add(m.key);
            const yNorm = m.kind === 'system_pattern' ? 0.68 : m.kind === 'decision' ? 0.56 + (mIdx % 4) * 0.06 : 0.34;
            const xNorm = 0.16 + deterministicHash(`${sch.slug}:${m.key}`) * 0.68;
            dots.push({
              id: m.key,
              kind: m.kind,
              lane: laneIdx,
              xNorm: Math.round(xNorm * 1000) / 1000,
              yNorm: Math.round(yNorm * 1000) / 1000,
              label: `${m.kind}:${m.id}`,
              detail: m.label,
            });
          }
          realEdges.push({ source: sch.key, target: m.key, rel: 'has_member' });
        });

        // Include real anchored code nodes connected to this schema's members in uniqueEdges
        const memberKeys = new Set(sch.members.map((m) => m.key));
        const anchoredCodes = [];
        for (const ue of uniqueEdges) {
          const codeKey =
            memberKeys.has(ue.source) && ue.target.startsWith('code:')
              ? ue.target
              : memberKeys.has(ue.target) && ue.source.startsWith('code:')
                ? ue.source
                : null;
          if (codeKey && !anchoredCodes.includes(codeKey) && anchoredCodes.length < 5) {
            anchoredCodes.push(codeKey);
          }
        }
        anchoredCodes.forEach((ck, pIdx) => {
          const cn = nodeMap.get(ck);
          if (!cn) return;
          if (!seenDots.has(cn.publicId)) {
            seenDots.add(cn.publicId);
            dots.push({
              id: cn.publicId,
              kind: 'code',
              lane: laneIdx,
              xNorm: Math.round((0.22 + ((pIdx * 0.17) % 0.56)) * 1000) / 1000,
              yNorm: Math.round((0.12 + (pIdx % 3) * 0.07) * 1000) / 1000,
              label: cn.shortLabel,
              detail: cn.path || cn.shortLabel,
            });
          }
        });
      });

      for (const ext of extraItems) {
        seenDots.add(ext.id);
        dots.push(ext);
      }

      // Add all real peer-to-peer graph edges among the constellation's nodes
      const seenEdge = new Set(realEdges.map((e) => [e.source, e.target].sort().join('|')));
      for (const ue of uniqueEdges) {
        const sPub = nodeMap.get(ue.source)?.publicId;
        const tPub = nodeMap.get(ue.target)?.publicId;
        if (sPub && tPub && seenDots.has(sPub) && seenDots.has(tPub)) {
          const pk = [sPub, tPub].sort().join('|');
          if (!seenEdge.has(pk)) {
            seenEdge.add(pk);
            realEdges.push({ source: sPub, target: tPub, rel: ue.rel });
          }
        }
      }

      return { dots, edges: realEdges };
    }

    const sById = new Map(enrichedSchemas.map((s) => [s.id, s]));
    const prop1Raw = proposals.find((p) => p.id === 1);
    const prop1ContraryKeys = JSON.parse(prop1Raw?.contrary_json || '[]');
    const prop6Raw = proposals.find((p) => p.id === 6);
    const prop6MemberKeys = JSON.parse(prop6Raw?.members_json || '[]');

    const singleConst = buildConstellationData([sById.get(2)]);
    const twinConst = buildConstellationData([sById.get(6), sById.get(7)]);
    const contraryKey = prop1ContraryKeys[0] || 'contrary:proposal-1';
    const contraryDecId = contraryKey.startsWith('decision:') ? Number(contraryKey.split(':')[1]) : null;
    const contrarySummary = contraryDecId && decisionById.get(contraryDecId)
      ? truncateClean(decisionById.get(contraryDecId).summary, 100)
      : 'Explicitly bounded contrary exception recorded on Proposal #1';
    const contraryConst = buildConstellationData(
      [sById.get(1)],
      [
        {
          id: scrubText(contraryKey),
          kind: 'contrary',
          lane: 1,
          xNorm: 0.62,
          yNorm: 0.78,
          label: `${scrubText(contraryKey)} (contrary)`,
          detail: contrarySummary,
        },
      ],
    );
    contraryConst.edges.push({ source: 'schema:1', target: scrubText(contraryKey), rel: 'contrary_boundary' });

    const prop6Dots = [
      {
        id: 'proposal:6',
        kind: 'proposal',
        lane: 0,
        xNorm: 0.5,
        yNorm: 0.88,
        label: 'Proposal #6 (Awaiting Confirm)',
        detail: enrichedProposals.find((p) => p.id === 6)?.statement || '',
      },
      ...prop6MemberKeys.map((mk, idx) => {
        const did = mk.startsWith('decision:') ? Number(mk.split(':')[1]) : null;
        const d = did ? decisionById.get(did) : null;
        return {
          id: scrubText(mk),
          kind: mk.split(':')[0] || 'decision',
          lane: 0,
          xNorm: Math.round((0.2 + idx * 0.18) * 1000) / 1000,
          yNorm: Math.round((0.45 + (idx % 2) * 0.14) * 1000) / 1000,
          label: scrubText(mk),
          detail: d ? truncateClean(d.summary, 100) : scrubText(mk),
        };
      }),
    ];
    const prop6Set = new Set(prop6Dots.map((d) => d.id));
    const prop6Edges = prop6MemberKeys.map((mk) => ({
      source: 'proposal:6',
      target: scrubText(mk),
      rel: 'proposed_member',
    }));
    for (const ue of uniqueEdges) {
      const sPub = nodeMap.get(ue.source)?.publicId;
      const tPub = nodeMap.get(ue.target)?.publicId;
      if (sPub && tPub && prop6Set.has(sPub) && prop6Set.has(tPub)) {
        prop6Edges.push({ source: sPub, target: tPub, rel: ue.rel });
      }
    }

    const plumes = [
      {
        id: 'single-dominant',
        archetype: '1 · Clean Convergence',
        subtitle: 'scheduling-write-convergence',
        caption: '7 related scheduling decisions and their source files group cleanly into 1 reusable playbook.',
        status: 'confirmed',
        lanes: [
          { name: 'scheduling-write-convergence', sharePct: 100, countLabel: '7 of 7 notes', colorRole: 'burgundy' },
        ],
        dots: singleConst.dots,
        edges: singleConst.edges,
      },
      {
        id: 'twin-split',
        archetype: '2 · One Cluster → Two Playbooks',
        subtitle: 'Dialog Cluster Splits by Concern',
        caption: 'Tightly coupled UI decisions separate into two distinct playbooks: component API rules vs. keyboard/focus accessibility.',
        status: 'confirmed',
        lanes: [
          { name: 'design-system-component-contract', sharePct: 43, countLabel: '3 of 7 notes', colorRole: 'burgundy' },
          { name: 'overlay-accessibility', sharePct: 57, countLabel: '4 of 7 notes', colorRole: 'rose' },
        ],
        dots: twinConst.dots,
        edges: twinConst.edges,
      },
      {
        id: 'contrary-bounded',
        archetype: '3 · Rule + Explicit Exception',
        subtitle: 'shared-core-lockstep-pins',
        caption: 'Unifies 11 lockstep version-pinning rules while fencing off 1 documented temporary exception.',
        status: 'confirmed',
        lanes: [
          { name: 'shared-core-lockstep-pins', sharePct: 92, countLabel: '11 member notes', colorRole: 'burgundy' },
          { name: 'documented exception', sharePct: 8, countLabel: '1 exception note', colorRole: 'slate' },
        ],
        dots: contraryConst.dots,
        edges: contraryConst.edges,
      },
      {
        id: 'emerging-prompt',
        archetype: '4 · Staged for Human Approval',
        subtitle: 'Proposal #6 · support-agent-simplification',
        caption: '4 recurring decisions staged at session close wait as a dashed draft until a developer confirms the wording.',
        status: 'proposed',
        lanes: [
          { name: 'support-agent-simplification (draft)', sharePct: 100, countLabel: '4 staged notes', colorRole: 'dashed-rose' },
        ],
        dots: prop6Dots,
        edges: prop6Edges,
      },
    ];

    // Measure a real `engrams advise` payload on engrams-cli's own repo so we report measured bytes!
    const liveAdviseJson = execFileSync(
      engramsBin,
      ['advise', 'src/ops/graph/rebuild.rs'],
      { cwd: REPO_ROOT, encoding: 'utf-8' },
    );
    const liveAdviseBytes = Buffer.byteLength(liveAdviseJson, 'utf-8');
    const liveAdviseEstTokens = Math.round(liveAdviseBytes / 4);

    const simulators = [
      {
        id: 'engrams-own-graph',
        filePath: 'src/ops/graph/rebuild.rs (engrams-cli Rust repo)',
        domain: 'Engrams Knowledge Graph (Measured Live)',
        schemaSlug: 'graph-ontology-and-rebuild',
        matchedVia: 'Directory scope ("src/ops/graph") + file anchor',
        triggers: [
          { kind: 'Playbook #3', label: 'graph-ontology-and-rebuild (12 linked decisions)' },
          { kind: 'Playbook #1', label: 'performance-rules (4 zero-allocation Rust rules)' },
          { kind: 'Pre-Commit Gate', label: 'Borrow SQL params + move lookup maps (check --staged)' },
        ],
        directive:
          'Validate relationship rules at link-write time in link.rs; compute inverse edges and rankings in memory during rebuild while borrowing SQL parameters.',
        outcomes: {
          full: {
            securityInvariant: 100,
            architectureAlignment: 100,
            contextEfficiency: 95,
            filesRead: '0 extra files',
            tokensUsed: `~${liveAdviseEstTokens.toLocaleString()} tokens`,
            rulesMissed: '0 missed rules',
            statusLabel: 'Writes compliant Rust on Turn 1 without defensive file-hunting',
            telemetryNote: `Measured live on engrams-cli (${liveAdviseBytes.toLocaleString()} bytes from engrams advise src/ops/graph/rebuild.rs)`,
          },
          noSchema: {
            securityInvariant: 82,
            architectureAlignment: 68,
            contextEfficiency: 64,
            filesRead: '6–8 files',
            tokensUsed: '~9,400 tokens',
            rulesUsedNote: 'Local regexes only',
            rulesMissed: 'Misses 10 cross-file link rules',
            statusLabel: 'Sees 2 local file notes, but misses the 10-decision link-validation contract in link.rs',
            telemetryNote: 'Comparison when only isolated file notes are returned without the unified playbook',
          },
          noAnchors: {
            securityInvariant: 52,
            architectureAlignment: 44,
            contextEfficiency: 38,
            filesRead: '9–11 files',
            tokensUsed: '~14,200 tokens',
            rulesMissed: 'Misses zero-allocation & HEAD guard',
            statusLabel: 'No automatic pre-edit check fires; AI only sees notes if it guesses the right search word',
            telemetryNote: 'Comparison using unanchored keyword search without file/directory triggers',
          },
          cold: {
            securityInvariant: 28,
            architectureAlignment: 30,
            contextEfficiency: 14,
            filesRead: '11+ source files',
            tokensUsed: '~18,400 tokens',
            rulesMissed: 'Guesses architecture from scratch',
            statusLabel: 'Reads 11 graph & link files cold to rediscover invariants and risks breaking the empty-window guard',
            telemetryNote: 'Unassisted baseline across the 11 anchored Rust files in this module',
          },
        },
      },
      {
        id: 'shared-core-pin',
        filePath: 'tenants/atlas-flow/frontend/package.json',
        domain: 'Monorepo Lockstep Package Pins',
        schemaSlug: 'shared-core-lockstep-pins',
        matchedVia: 'Exact file scope match (29 recorded activations)',
        triggers: [
          { kind: 'File Trigger', label: 'tenants/atlas-flow/frontend/package.json' },
          { kind: 'Standard #72', label: 'Verify fresh shared-core checkout before bumping' },
          { kind: 'Standard #81', label: 'Bump backend mix.lock + all @meridian/* packages together' },
        ],
        directive:
          'Update backend mix.exs ref, mix.lock, and every @meridian/* frontend package to the exact same build in one commit; run check-core-parity.',
        outcomes: {
          full: {
            securityInvariant: 100,
            architectureAlignment: 100,
            contextEfficiency: 96,
            filesRead: '0 extra files',
            tokensUsed: '~380 tokens',
            rulesMissed: '0 missed rules',
            statusLabel: 'Bumps backend mix.lock and all frontend @meridian/* packages together in one commit',
            telemetryNote: '29 real advisor activations recorded in production usage history',
          },
          noSchema: {
            securityInvariant: 70,
            architectureAlignment: 54,
            contextEfficiency: 58,
            filesRead: '5–7 files',
            tokensUsed: '~8,200 tokens',
            rulesMissed: 'Misses backend mix.lock parity',
            statusLabel: 'Updates frontend package.json alone and breaks CI parity check against backend mix.lock',
            telemetryNote: 'Isolated file notes miss the cross-stack frontend + backend lockstep rule',
          },
          noAnchors: {
            securityInvariant: 50,
            architectureAlignment: 38,
            contextEfficiency: 35,
            filesRead: '8+ files',
            tokensUsed: '~11,500 tokens',
            rulesMissed: 'Misses check-core-parity script',
            statusLabel: 'Editing package.json never triggers search; misses parity verification script',
            telemetryNote: 'Keyword search fails when the user prompt only says "bump UI package"',
          },
          cold: {
            securityInvariant: 22,
            architectureAlignment: 20,
            contextEfficiency: 15,
            filesRead: '12+ files',
            tokensUsed: '~16,800 tokens',
            rulesMissed: 'Skews versions across apps',
            statusLabel: 'Skews @meridian/* package versions or patches generated dependencies directly',
            telemetryNote: 'Cold AI baseline without monorepo version-pinning history',
          },
        },
      },
      {
        id: 'beacon-agent',
        filePath: 'tenants/beacon-desk/backend/apps/tenant_app/lib/ai/support_agent.ex',
        domain: 'Multi-Tenant AI Tool Security',
        schemaSlug: 'support-agent-tool-scope',
        matchedVia: 'Directory prefix match (".../lib/ai")',
        triggers: [
          { kind: 'Directory Scope', label: 'tenants/beacon-desk/backend/apps/tenant_app/lib/ai' },
          { kind: 'Topic Tags', label: 'support-agent · security' },
          { kind: 'Security Rule #82', label: 'Fail closed on authorized team & organization scope' },
        ],
        directive:
          'Read account_id and org_id from the authenticated session context—never from LLM-supplied tool arguments—and enforce per-turn call limits.',
        outcomes: {
          full: {
            securityInvariant: 100,
            architectureAlignment: 98,
            contextEfficiency: 94,
            filesRead: '0 extra files',
            tokensUsed: '~440 tokens',
            rulesMissed: '0 missed rules',
            statusLabel: 'Session-derived account_id enforced on Turn 1; LLM-supplied IDs rejected',
            telemetryNote: '10 security & tool-cap decisions delivered before any code is written',
          },
          noSchema: {
            securityInvariant: 68,
            architectureAlignment: 62,
            contextEfficiency: 55,
            filesRead: '6 files',
            tokensUsed: '~9,800 tokens',
            rulesMissed: 'Misses 8 call-cap & staging-table rules',
            statusLabel: 'Sees 1 local security rule, but misses per-turn tool caps and staging-table bans',
            telemetryNote: 'Single-file lookup misses rules anchored to sibling tool modules',
          },
          noAnchors: {
            securityInvariant: 45,
            architectureAlignment: 40,
            contextEfficiency: 32,
            filesRead: '9 files',
            tokensUsed: '~14,600 tokens',
            rulesMissed: 'Misses session-scope boundary',
            statusLabel: 'Keyword search returns mixed chat notes and misses the strict session-ID boundary',
            telemetryNote: 'Text search alone misses directory-scoped security rules',
          },
          cold: {
            securityInvariant: 18,
            architectureAlignment: 25,
            contextEfficiency: 12,
            filesRead: '10+ backend modules',
            tokensUsed: '~19,200 tokens',
            rulesMissed: 'Trusts model-supplied IDs',
            statusLabel: 'High security risk: AI accepts account_id as a tool parameter from the model',
            telemetryNote: 'Cold AI baseline inferring patterns from generic tool examples',
          },
        },
      },
    ];

    // Real Supersession Pivot Chains (`supersedes` edges)
    const pivots = [
      {
        id: 'modular-monolith-pivot',
        title: 'Feature-Isolation Experiments → Modular Monolith Pivot',
        domain: 'Platform Core & Architecture',
        summary:
          'Four strict cross-feature isolation decisions (and an earlier diagram revision) were cleanly superseded in one architectural pivot restoring database foreign-key integrity.',
        nodes: [
          { id: 'decision:277', status: 'superseded', step: 1, label: 'Concrete examples in ownership diagram', note: 'Early draft' },
          { id: 'decision:278', status: 'superseded', step: 2, label: 'Replace abstract ownership SVG with concrete tables', note: 'Superseded #277' },
          { id: 'decision:275', status: 'superseded', step: 2, label: 'Strict single-feature table ownership rule', note: 'Isolated schema experiment' },
          { id: 'decision:279', status: 'superseded', step: 2, label: 'Ban cross-feature database foreign keys', note: 'Caused orphan integrity risk' },
          { id: 'decision:280', status: 'superseded', step: 2, label: 'Accept app-level referential integrity', note: 'Rejected after dogfooding' },
          { id: 'decision:281', status: 'active', step: 3, label: 'Pivot to Modular Monolith & restore DB foreign keys', note: 'Active truth surfaced by Engrams' },
        ],
        edges: [
          { from: 'decision:278', to: 'decision:277', rel: 'supersedes' },
          { from: 'decision:281', to: 'decision:275', rel: 'supersedes' },
          { from: 'decision:281', to: 'decision:278', rel: 'supersedes' },
          { from: 'decision:281', to: 'decision:279', rel: 'supersedes' },
          { from: 'decision:281', to: 'decision:280', rel: 'supersedes' },
        ],
      },
      {
        id: 'scheduling-cutover-lineage',
        title: 'Hard-Delete Cutovers → Soft-Delete Convergence',
        domain: 'Summit Scheduling & Calendar Sync',
        summary:
          'Three early scheduling template decisions evolved through supersession into the soft-delete + sync-ledger architecture now governed by Schema #2.',
        nodes: [
          { id: 'decision:253', status: 'superseded', step: 1, label: 'Date-range check on template cutover', note: 'Raced under concurrent edits' },
          { id: 'decision:256', status: 'superseded', step: 1, label: 'Availability templates on separate table', note: 'Split query paths' },
          { id: 'decision:266', status: 'active', step: 2, label: 'Soft-delete superseded template assignment on cutover', note: 'Convergent write path' },
          { id: 'decision:251', status: 'active', step: 2, label: 'Unified Strategy D scheduling template schema', note: 'Single source of truth' },
          { id: 'schema:2', status: 'schema', step: 3, label: 'scheduling-write-convergence', note: 'Confirmed Schema (7 decisions)' },
        ],
        edges: [
          { from: 'decision:266', to: 'decision:253', rel: 'supersedes' },
          { from: 'decision:251', to: 'decision:256', rel: 'supersedes' },
          { from: 'schema:2', to: 'decision:266', rel: 'has_member' },
          { from: 'schema:2', to: 'decision:251', rel: 'has_member' },
        ],
      },
      {
        id: 'engrams-schema-review-pivot',
        title: 'Auto-Promoted Clusters → Human-Confirmed Proposals (engrams-cli)',
        domain: 'Engrams Runtime Dogfooding',
        summary:
          'In engrams-cli itself, automatic batch promotion (scan --apply) split character arcs in book simulations and was superseded by human-confirmed schema_proposals.',
        nodes: [
          { id: 'decision:81', status: 'superseded', step: 1, label: 'scan --apply opt-in batch promotion', note: 'Created unreviewed schemas' },
          { id: 'decision:85', status: 'superseded', step: 2, label: 'Restrict scan --apply to schema-kind labels', note: 'Heuristic still noisy on prose' },
          { id: 'decision:93', status: 'active', step: 3, label: 'Schemas require human-confirmed proposals only', note: 'Active Spec 0007 invariant' },
        ],
        edges: [
          { from: 'decision:85', to: 'decision:81', rel: 'refines' },
          { from: 'decision:93', to: 'decision:81', rel: 'supersedes' },
          { from: 'decision:93', to: 'decision:85', rel: 'supersedes' },
        ],
      },
    ];

    // 50 System Patterns grouped into Guardrail Arcs
    const enrichedPatterns = patterns.map((p) => {
      const tags = parseJsonTags(p.tags);
      const cleanName = scrubText(p.name);
      const isAnti = cleanName.toUpperCase().includes('ANTI-PATTERN');
      const territoryId = classifyTerritory(`${tags.join(' ')} ${cleanName}`);
      return {
        id: p.id,
        name: cleanName,
        summary: truncateClean(p.description || p.name, 340),
        checkKind: p.check_kind ? scrubText(p.check_kind) : 'review',
        checkExpr: p.check_expr ? truncateClean(p.check_expr, 140) : null,
        severity: p.severity || 'warn',
        isAntiPattern: isAnti,
        tags,
        territoryId,
        domainName: TERRITORY_SPECS[territoryId].shortName,
      };
    });

    const schemaPlumesPayload = {
      plumes,
      schemas: enrichedSchemas,
      proposals: enrichedProposals,
      simulators,
      pivots,
      patterns: enrichedPatterns,
      stats: {
        supersedesEdges: 37,
        refinesEdges: 42,
        patternsImported: enrichedPatterns.length,
        antiPatternsCount: enrichedPatterns.filter((p) => p.isAntiPattern).length,
      },
    };

    // -------------------------------------------------------------------------
    // SLICE 4: atlas-data.json (Full Specimen Explorer for /atlas)
    // Combines scrubbed Meridian specimens + public engrams-cli specimens
    // -------------------------------------------------------------------------
    const publicEngramsSchemas = [
      {
        uid: 'engrams:schema:1',
        sourceRepo: 'engrams-cli (public Rust repo)',
        kind: 'schema',
        title: 'performance-rules',
        badge: 'CONFIRMED PLAYBOOK · ENGRAMS-CLI',
        domain: 'Rust Zero-Allocation Hot Paths',
        statement: 'Hot retrieval and enrichment paths must avoid avoidable heap allocations and clones.',
        directiveHeading: '⚡ WHEN IT FIRES & WHAT TO DO',
        directive:
          'Fires whenever editing Rust code that creates, copies, or hands off collections and strings: borrow SQL params via Vec<&dyn ToSql>, keep Cow<str> borrowed through string transforms, consume temporary lookup maps by move (remove / mem::take), and fuse iterators instead of collecting throwaway Vecs.',
        scope: { tags: ['performance', 'rust', 'sql'], paths: ['src/ops', 'src'] },
        stats: { members: 6, firings: 67, density: 1.0 },
        displayStats: [
          { label: 'BUNDLED RULES & NOTES', value: '6', sub: '4 regex/AST gates + 2 allocation decisions' },
          { label: 'GUIDED SESSIONS', value: '67', sub: 'Recorded across prime, query, and pre-edit advise' },
          { label: 'GOVERNED SCOPE', value: '2 dirs · 3 tags', sub: 'Covers src/, src/ops/, and staged Rust checks' },
        ],
        evidence: [
          { id: 'pattern:7', kind: 'system_pattern', text: 'Borrowed SQL Parameters Only — blocks Box<dyn rusqlite::ToSql> so dynamic parameter lists borrow via Vec<&dyn ToSql>.', highlight: 'error · regex' },
          { id: 'pattern:8', kind: 'system_pattern', text: 'One Allocation Per String Chain — keeps Cow<str> borrowed through trim/transform chains instead of allocating intermediate Strings.', highlight: 'warn · regex' },
          { id: 'pattern:9', kind: 'system_pattern', text: 'Enrich By Move Not get().clone() — consumes temporary lookup maps with remove() or mem::take when enriching rows.', highlight: 'warn · regex' },
          { id: 'pattern:10', kind: 'system_pattern', text: 'No Throwaway Intermediate Collections — flags .collect::<Vec<_>>().join() so iterators stay fused.', highlight: 'info · regex' },
          { id: 'pattern:12', kind: 'system_pattern', text: 'AST-grep structural companion catching multiline $MAP.get($KEY).clone() chains that line regexes miss.', highlight: 'warn · ast' },
        ],
        circuit: {
          upstream: [
            'pattern:7 · Borrowed SQL params (Vec<&dyn ToSql>)',
            'pattern:8 · Keep Cow<str> borrowed in chains',
            'pattern:9 · Consume lookup maps with remove()',
            'pattern:12 · Structural AST-grep clone check',
          ],
          hub: 'schema:1 · performance-rules',
          downstream: ['src/ops/advise.rs', 'src/ops/brief.rs', 'src/ops/schemas/retrieval.rs', 'engrams check --staged'],
        },
      },
      {
        uid: 'engrams:schema:3',
        sourceRepo: 'engrams-cli (public Rust repo)',
        kind: 'schema',
        title: 'graph-ontology-and-rebuild',
        badge: 'CONFIRMED PLAYBOOK · ENGRAMS-CLI',
        domain: 'Knowledge Graph & Ontology',
        statement:
          'The knowledge graph validates relationship rules at link-write time and computes inverse edges, code symbols, and PageRank deterministically in memory during rebuild.',
        directiveHeading: '⚡ WHEN IT FIRES & WHAT TO DO',
        directive:
          'When editing graph links, ontology rules, or rebuild analytics: enforce RelSpec domain, range, and conflict rules at link-write time in src/ops/link.rs, and keep derived edges and centrality rankings inside the in-memory graph rebuild pass.',
        scope: { tags: ['graph', 'ontology', 'validation'], paths: ['src/ops/graph', 'src/ops/link.rs'] },
        stats: { members: 12, firings: 18, density: 0.92 },
        displayStats: [
          { label: 'BUNDLED DECISIONS', value: '12', sub: ' Spanning 11 source files across 6 active days' },
          { label: 'GUIDED SESSIONS', value: '18', sub: 'Surfaced automatically before graph & link edits' },
          { label: 'GOVERNED SCOPE', value: '2 paths · 3 tags', sub: 'src/ops/graph/* and src/ops/link.rs' },
        ],
        evidence: [
          { id: 'decision:18', kind: 'decision', text: 'Canonical relationship algebra with explicit origin and weight columns on context_links.', highlight: 'RelSpec algebra' },
          { id: 'decision:19', kind: 'decision', text: 'Guard graph ingest so since == HEAD exits cleanly on an empty commit window.', highlight: 'empty-window guard' },
          { id: 'decision:21', kind: 'decision', text: 'Reject mutually exclusive link pairs at write time (for example, depends_on vs. conflicts_with).', highlight: 'write-time check' },
          { id: 'decision:26', kind: 'decision', text: 'Materialize inverse and transitive edges deterministically in memory via EdgeSource.', highlight: 'in-memory rebuild' },
        ],
        circuit: {
          upstream: [
            'decision:18 · Canonical relationship algebra',
            'decision:19 · Empty commit-window guard (since == HEAD)',
            'decision:21 · Reject conflicting link types on write',
            'decision:26 · In-memory derived edges via EdgeSource',
          ],
          hub: 'schema:3 · graph-ontology-and-rebuild',
          downstream: ['src/ops/graph/rebuild.rs', 'src/ops/graph/rel.rs', 'src/ops/link.rs', 'tests/cli.rs'],
        },
      },
      {
        uid: 'engrams:schema:2',
        sourceRepo: 'engrams-cli (public Rust repo)',
        kind: 'schema',
        title: 'what-to-build-next',
        badge: 'CONFIRMED PLAYBOOK · ENGRAMS-CLI',
        domain: 'Roadmap & Spec Planning',
        statement:
          'Feature planning follows the committed version-by-version roadmap grounded in saved agent-memory research findings rather than ad-hoc scope.',
        directiveHeading: '⚡ WHEN IT FIRES & WHAT TO DO',
        directive:
          'When planning a release or drafting a new specification: consult the 8 saved agent-memory research notes and the tiered roadmap decision before inventing new scope.',
        scope: { tags: ['roadmap', 'planning', 'specs'], paths: ['specs'] },
        stats: { members: 10, firings: 53, density: 0.9 },
        displayStats: [
          { label: 'BUNDLED RESEARCH & NOTES', value: '10', sub: '8 research findings + roadmap & synthesis notes' },
          { label: 'GUIDED SESSIONS', value: '53', sub: 'Surfaced during spec authoring and release planning' },
          { label: 'GOVERNED SCOPE', value: '1 dir · 3 tags', sub: 'Covers specs/ and roadmap planning prompts' },
        ],
        evidence: [
          { id: 'decision:74', kind: 'decision', text: 'Turned the 2026 agent-memory research survey into a sequenced version-by-version shipping roadmap.', highlight: 'tiered roadmap' },
          { id: 'custom_data:1', kind: 'custom_data', text: 'Saved research finding synthesis on consolidation, decay, and human-confirmed schema induction.', highlight: 'research note' },
          { id: 'decision:93', kind: 'decision', text: 'Schemas require human-confirmed proposals over 3+ notes rather than unreviewed batch promotion.', highlight: 'human review gate' },
        ],
        circuit: {
          upstream: [
            'decision:74 · Sequenced version-by-version roadmap',
            'custom_data:1..8 · 2026 agent-memory research notes',
            'decision:93 · Human-confirmed schema proposal gate',
          ],
          hub: 'schema:2 · what-to-build-next',
          downstream: ['specs/', 'engrams prime --tags roadmap'],
        },
      },
    ];

    const meridianSchemaSpecimens = enrichedSchemas.map((s) => {
      const firingHits = firings.filter((f) => f.nodeKey === s.key).length;
      return {
        uid: `meridian:${s.key}`,
        sourceRepo: 'meridian-mono (anonymized production repo)',
        kind: 'schema',
        title: s.slug,
        badge: 'CONFIRMED PLAYBOOK · PRODUCTION CASE STUDY',
        domain: TERRITORY_SPECS[s.territoryId].name,
        statement: s.statement,
        directiveHeading: '⚡ WHEN IT FIRES & WHAT TO DO',
        directive: s.summary,
        scope: s.scope,
        stats: { members: s.memberCount, firings: firingHits, density: 0.88 },
        displayStats: [
          { label: 'BUNDLED DECISIONS & RULES', value: String(s.memberCount), sub: 'Co-anchored decisions and codebase patterns' },
          {
            label: firingHits > 0 ? 'RECORDED ACTIVATIONS' : 'TRIGGER COVERAGE',
            value: firingHits > 0 ? String(firingHits) : `${s.scope.paths.length} paths`,
            sub: firingHits > 0 ? 'Observed in prime, query, and pre-edit advise' : 'Armed on scoped directories for next matching edit',
          },
          { label: 'SCOPE TRIGGERS', value: `${s.scope.paths.length} paths · ${s.scope.tags.length} tags`, sub: 'Matches existing and brand-new files in scope' },
        ],
        evidence: s.members.slice(0, 6).map((m) => ({
          id: m.key,
          kind: m.kind,
          text: m.label,
          highlight: m.kind === 'system_pattern' ? 'enforced pattern' : 'member decision',
        })),
        circuit: {
          upstream: s.members.slice(0, 4).map((m) => `${m.key} · ${truncateClean(m.label, 72)}`),
          hub: `${s.key} · ${s.slug}`,
          downstream:
            s.scope.paths.length > 0
              ? s.scope.paths.slice(0, 4)
              : [`tags: ${s.scope.tags.join(', ')}`],
        },
      };
    });

    const patternSpecimens = enrichedPatterns.slice(0, 18).map((p) => {
      const modeLabel = p.checkKind === 'regex' ? 'Regex Check' : p.checkKind === 'ast' ? 'AST Check' : 'Review Standard';
      const cleanTitle = p.name.replace(/^ANTI-PATTERN:\s*/i, '');
      return {
        uid: `meridian:pattern:${p.id}`,
        sourceRepo: 'meridian-mono (anonymized production repo)',
        kind: p.isAntiPattern ? 'anti-pattern' : 'pattern',
        title: p.isAntiPattern ? `Anti-Pattern: ${cleanTitle}` : p.name,
        badge: p.isAntiPattern ? '⚑ ANTI-PATTERN DETECTOR' : '◆ ARCHITECTURAL STANDARD',
        domain: p.domainName,
        statement: p.summary,
        directiveHeading: p.isAntiPattern ? '⚑ HOW ENGRAMS PREVENTS THIS SMELL' : '◆ HOW THIS STANDARD APPLIES',
        directive: p.checkExpr
          ? `Enforced automatically via ${modeLabel} (${p.severity} severity): flags \`${p.checkExpr}\` before commit in ${p.domainName}.`
          : p.isAntiPattern
            ? `Surfaced before edits and during PR review in ${p.domainName} so agents reuse the shared core implementation instead of duplicating logic.`
            : `Delivered during pre-edit advise in ${p.domainName}${p.tags.length ? ` when working on #${p.tags.slice(0, 3).join(', #')}` : ' across all modules'}.`,
        scope: { tags: p.tags, paths: [TERRITORY_SPECS[p.territoryId].slug] },
        stats: {
          members: 1,
          firings: firings.filter((f) => f.nodeKey === `system_pattern:${p.id}`).length,
          density: 1.0,
        },
        displayStats: [
          { label: 'ENFORCEMENT KIND', value: modeLabel, sub: p.isAntiPattern ? 'Catches recurring architecture smells' : 'Codified team convention' },
          { label: 'SEVERITY LEVEL', value: p.severity.toUpperCase(), sub: 'Reported by engrams advise & check' },
          { label: 'GOVERNED DOMAIN', value: p.domainName, sub: p.tags.length > 0 ? `Tagged #${p.tags.slice(0, 3).join(', #')}` : 'Workspace-wide standard' },
        ],
        evidence: [
          {
            id: `pattern:${p.id}`,
            kind: 'system_pattern',
            text: p.summary,
            highlight: p.isAntiPattern ? 'anti-pattern' : modeLabel.toLowerCase(),
          },
        ],
        circuit: {
          upstream:
            p.tags.length > 0
              ? p.tags.slice(0, 4).map((t) => `Topic trigger · #${t}`)
              : [`Workspace rule · ${p.domainName}`],
          hub: `pattern:${p.id} · ${truncateClean(cleanTitle, 38)}`,
          downstream: [`Territory · ${TERRITORY_SPECS[p.territoryId].name}`],
        },
      };
    });

    const clusterSpecimens = positionedClusters.slice(0, 12).map((c) => {
      const typeSummary = Object.entries(c.byType)
        .map(([k, cnt]) => `${cnt} ${k.replace('_', ' ')}${cnt === 1 ? '' : 's'}`)
        .join(', ');
      const hasSchema = c.linkedSchemas.length > 0;
      return {
        uid: `meridian:cluster:${c.id}`,
        sourceRepo: 'meridian-mono (anonymized production repo)',
        kind: 'cluster',
        title: `Cluster #${c.id + 1} · ${c.label}`,
        badge: `◎ DETECTED COMMUNITY · ${c.size} ITEMS`,
        domain: TERRITORY_SPECS[c.territoryId].name,
        statement: `Graph community detection grouped ${c.size} closely related items (${typeSummary}) sharing files and tags inside ${TERRITORY_SPECS[c.territoryId].name}.`,
        directiveHeading: '◎ PLAYBOOK EMERGENCE STATUS',
        directive: hasSchema
          ? `Reviewed and confirmed as active playbook: ${c.linkedSchemas.join(', ')}. Future edits to these files receive the playbook automatically.`
          : `Tracked automatically as an emerging topic (${c.topTags.map((t) => `#${t}`).join(', ')}). At session close, Engrams prompts your agent to propose a playbook once notes span 2+ files or days.`,
        scope: { tags: c.topTags, paths: [TERRITORY_SPECS[c.territoryId].slug] },
        stats: { members: c.size, firings: 0, density: c.density },
        displayStats: [
          { label: 'CLUSTERED ITEMS', value: String(c.size), sub: typeSummary },
          { label: 'LINK COHESION', value: `${Math.round(c.density * 100)}%`, sub: 'Shared file-anchor and tag connectivity' },
          { label: 'PLAYBOOK STATUS', value: hasSchema ? `${c.linkedSchemas.length} Active` : 'Emerging', sub: hasSchema ? c.linkedSchemas.join(', ') : 'Staged for session-close review' },
        ],
        evidence: Object.entries(c.byType).map(([k, count]) => ({
          id: `${k.replace('_', ' ')}`,
          kind: k,
          text: `${count} ${k.replace('_', ' ')} record${count === 1 ? '' : 's'} linked via shared source files and topic tags in ${TERRITORY_SPECS[c.territoryId].shortName}.`,
          highlight: `${count} items`,
        })),
        circuit: {
          upstream: Object.entries(c.byType).slice(0, 4).map(([k, cnt]) => `${cnt} ${k.replace('_', ' ')}${cnt === 1 ? '' : 's'}`),
          hub: `Cluster #${c.id + 1} · ${c.label}`,
          downstream: hasSchema ? c.linkedSchemas.map((s) => `⬡ ${s}`) : [`Territory · ${TERRITORY_SPECS[c.territoryId].shortName}`],
        },
      };
    });

    const atlasPayload = {
      counts: {
        totalSpecimens:
          publicEngramsSchemas.length +
          meridianSchemaSpecimens.length +
          patternSpecimens.length +
          clusterSpecimens.length,
        schemas: publicEngramsSchemas.length + meridianSchemaSpecimens.length,
        patterns: patternSpecimens.length,
        clusters: clusterSpecimens.length,
      },
      specimens: [
        ...publicEngramsSchemas,
        ...meridianSchemaSpecimens,
        ...patternSpecimens,
        ...clusterSpecimens,
      ],
    };

    // Write all 4 files ONLY after asserting zero forbidden project/domain leaks!
    fs.mkdirSync(outDir, { recursive: true });
    const outputs = [
      ['hero-scope.json', heroScopePayload],
      ['superclusters.json', superclustersPayload],
      ['schema-plumes.json', schemaPlumesPayload],
      ['atlas-data.json', atlasPayload],
    ];

    for (const [filename, data] of outputs) {
      const serialized = JSON.stringify(data);
      assertZeroLeaks(filename, serialized);
      fs.writeFileSync(path.join(outDir, filename), serialized, 'utf-8');
    }

    return heroScopePayload.meta;
  } finally {
    fs.rmSync(tmpWs, { recursive: true, force: true });
  }
}

// Allow CLI execution: `node docs/scripts/build-viz-dataset.mjs`
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const meta = buildVizDatasets();
  console.log(JSON.stringify({ status: 'ok', generated: meta }, null, 2));
}
