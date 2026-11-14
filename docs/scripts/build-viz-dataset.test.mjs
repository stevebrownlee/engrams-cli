import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  ALIAS_RULES,
  scrubText,
  scrubPath,
  findForbiddenLeaks,
} from './viz-scrubber.mjs';
import { buildVizDatasets } from './build-viz-dataset.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));

test('scrubText and scrubPath replace all project, tenant, module, clinical, and ticket tokens without corrupting English words', () => {
  const rawSample = [
    'When tenants/harbor/backend/apps/tnt/lib/tnt/patient_agent.ex calls TNT.AI.Tools.PatientScope,',
    'move core-libs/libcore and @allhailai/core-ui + @firsthandcares/ui in tenants/firsthand-helpinghand2',
    'and tenants/acme and tenants/aha-internal under /opt/all_hail_ai/omnibox/.pilot/specs.',
    'Check FhWeb, fh_web, HarborwellHealth, IsjWorkflow, get_isj_workflow, psj, cdi_workflows, toc_intakes,',
    'hedis, econsent, gcal-sync, cortex, radp, @soar_users, @strive, Users/stevebrownlee,',
    'tickets HWH-54, AHA-308, AC-42, AVI-19, TEM-4, DENS-7, ICD-10, and PILOT protocol atomic author stock.',
  ].join(' ');

  const scrubbed = scrubText(rawSample);

  assert.equal(findForbiddenLeaks(scrubbed).length, 0, `Unexpected leaks: ${JSON.stringify(findForbiddenLeaks(scrubbed))}`);
  assert.match(scrubbed, /beacon-desk/);
  assert.match(scrubbed, /shared-core/);
  assert.match(scrubbed, /@meridian\/ui-kit/);
  assert.match(scrubbed, /summit-ops/);
  assert.match(scrubbed, /atlas-flow/);
  assert.match(scrubbed, /meridian-internal/);
  assert.match(scrubbed, /meridian-mono/);
  assert.match(scrubbed, /support_agent\.ex/);
  assert.match(scrubbed, /AccountScope/);
  assert.match(scrubbed, /SummitWeb/);
  assert.match(scrubbed, /REQ-42/);
  assert.match(scrubbed, /IntakeWorkflow/);
  assert.match(scrubbed, /OPS-54/);
  assert.match(scrubbed, /CORE-308/);
  assert.match(scrubbed, /FLOW-19/);
  assert.match(scrubbed, /SYNC-4/);
  assert.match(scrubbed, /UI-7/);
  assert.match(scrubbed, /CODE-10/);
  // Must NOT corrupt substrings inside ordinary technical English words
  assert.match(scrubbed, /\bprotocol\b/);
  assert.match(scrubbed, /\batomic\b/);
  assert.match(scrubbed, /\bauthor\b/);
  assert.match(scrubbed, /\bstock\b/);

  const p = scrubPath('/opt/all_hail_ai/omnibox/tenants/harbor/backend/apps/tnt/mix.exs');
  assert.equal(p, 'workspace/meridian-mono/tenants/beacon-desk/backend/apps/tenant_app/mix.exs');
});

test('findForbiddenLeaks is derived from ALIAS_RULES and rejects every raw project/tenant/domain token', () => {
  assert.ok(ALIAS_RULES.length >= 30, 'Expected comprehensive single-source alias rule table');

  const dirtyFixtures = [
    'tenants/harbor/frontend/package.json',
    'core-libs/libcore/apps/core',
    '@allhailai/design-system',
    '@firsthandcares/calendar',
    'tenants/firsthand-helpinghand2/backend',
    'tenants/acme/workflows',
    'tenants/aha-internal/training',
    '/opt/all_hail_ai/omnibox',
    'Users/stevebrownlee/.omp',
    'TNT.PatientAgent and FhWeb.Router',
    'PILOT spec in .pilot/specs',
    'patient-agent and PatientScope',
    'IsjWorkflow and toc_intakes and cdi_workflows and psj and hedis and econsent and gcal-sync',
    'cortex feedback and radp review and @soar_users and @strive',
    'Tickets HWH-54, AHA-12, AC-104, AVI-9, TEM-2, DENS-8, ICD-10',
  ];

  for (const fixture of dirtyFixtures) {
    const leaks = findForbiddenLeaks(fixture);
    assert.ok(leaks.length > 0, `Expected leak detector to catch: "${fixture}"`);
    const cleaned = scrubText(fixture);
    assert.deepEqual(
      findForbiddenLeaks(cleaned),
      [],
      `Expected cleaned text "${cleaned}" (from "${fixture}") to have zero leaks`,
    );
  }
});

test('committed public JSON slices and built dist output are reconciled, allowlisted, and zero-leak', () => {
  const outDir = path.resolve(__dirname, '..', 'public', 'data');
  const defaultExport = path.join(process.env.HOME || '', 'Code/Steve/tools/agentic-files/engrams_export');
  const summary =
    process.env.REGEN_VIZ_DATA === '1' && fs.existsSync(defaultExport)
      ? buildVizDatasets({ exportDir: defaultExport, outDir })
      : JSON.parse(fs.readFileSync(path.join(outDir, 'hero-scope.json'), 'utf-8')).meta;
  assert.equal(summary.graphNodesTotal, 1503);
  assert.deepEqual(summary.nodesByType, {
    progress_entry: 525,
    decision: 465,
    code: 342,
    pr: 66,
    system_pattern: 50,
    custom_data: 48,
    schema: 7,
  });
  assert.equal(summary.graphEdgesTotal, 3137);
  assert.equal(summary.manualEdges, 587);
  assert.equal(summary.derivedEdges, 2550);
  assert.equal(summary.giantComponentNodes, 887);
  assert.equal(summary.louvainClusters, 106);
  assert.equal(summary.firingEvents, 163);

  // 2. Verify emitted files exist, pass zero-leak gate, and obey field allowlists
  const expectedFiles = [
    'hero-scope.json',
    'superclusters.json',
    'schema-plumes.json',
    'atlas-data.json',
  ];

  for (const file of expectedFiles) {
    const fullPath = path.join(outDir, file);
    assert.ok(fs.existsSync(fullPath), `Missing generated file ${file}`);
    const rawJson = fs.readFileSync(fullPath, 'utf-8');
    const leaks = findForbiddenLeaks(rawJson);
    assert.deepEqual(leaks, [], `Leaks found in ${file}: ${JSON.stringify(leaks.slice(0, 10))}`);
  }

  // 3. Verify Hero Scope ring math accounts for all 1,503 graph nodes + 106 cluster ring markers
  const hero = JSON.parse(fs.readFileSync(path.join(outDir, 'hero-scope.json'), 'utf-8'));
  const ring1Count = hero.nodes.filter((n) => n.ring === 1).length; // 525 progress + 342 code + 66 pr = 933
  const ring2Count = hero.nodes.filter((n) => n.ring === 2).length; // 465 decision + 50 pattern + 48 custom_data = 563
  const ring4Count = hero.nodes.filter((n) => n.ring === 4).length; // 7 schemas
  assert.equal(ring1Count, 933);
  assert.equal(ring2Count, 563);
  assert.equal(ring4Count, 7);
  assert.equal(ring1Count + ring2Count + ring4Count, 1503);
  assert.equal(hero.clustersRing.length, 106);
  assert.equal(hero.firings.length, 163);

  // Every single bulk node (all 1,503) must NOT leak raw prose/UUIDs/commit SHAs
  for (const node of hero.nodes) {
    assert.equal(node.rationale, undefined);
    assert.equal(node.implementation_details, undefined);
    assert.equal(node.uuid, undefined);
    assert.equal(node.commit_sha, undefined);
  }

  // 3b. Verify single-schema 2D Knowledge Graph (`support-agent-tool-scope`, schema:3)
  assert.ok(hero.heroGraph, 'Expected heroGraph 2D knowledge graph payload');
  assert.equal(hero.heroGraph.schemas.length, 1);
  assert.equal(hero.heroGraph.schemas[0].id, 3);
  assert.equal(hero.heroGraph.schemas[0].slug, 'support-agent-tool-scope');
  assert.ok(hero.heroGraph.nodes.length >= 28 && hero.heroGraph.nodes.length <= 75);
  assert.ok(hero.heroGraph.edges.length >= 27 && hero.heroGraph.edges.length <= 110);

  const hgIds = new Set(hero.heroGraph.nodes.map((n) => n.id));
  for (const n of hero.heroGraph.nodes) {
    assert.equal(typeof n.x, 'number');
    assert.equal(typeof n.y, 'number');
    assert.deepEqual(n.schemaIds, [3]);
    assert.equal(n.rationale, undefined);
    assert.equal(n.uuid, undefined);
  }
  for (const e of hero.heroGraph.edges) {
    assert.ok(hgIds.has(e.source), `Missing heroGraph edge source ${e.source}`);
    assert.ok(hgIds.has(e.target), `Missing heroGraph edge target ${e.target}`);
    assert.deepEqual(e.schemaIds, [3]);
  }

  // Prove every displayed node is genuinely reachable in <= 2 hops from schema:3 over heroGraph.edges
  const hgAdj = new Map(hero.heroGraph.nodes.map((n) => [n.id, new Set()]));
  for (const e of hero.heroGraph.edges) {
    hgAdj.get(e.source).add(e.target);
    hgAdj.get(e.target).add(e.source);
  }
  const reachable = new Set(['schema:3']);
  const hop1 = [...(hgAdj.get('schema:3') || [])];
  assert.equal(hop1.length, 10, 'Expected all 10 direct 1-hop members of schema:3');
  for (const m of hop1) {
    reachable.add(m);
    for (const nb of hgAdj.get(m) || []) {
      reachable.add(nb);
    }
  }
  for (const n of hero.heroGraph.nodes) {
    assert.ok(reachable.has(n.id), `Node ${n.id} is not reachable in <= 2 hops from schema:3`);
  }

  // 3c. Verify default `engramsHeroGraph` (`graph-ontology-and-rebuild` from engrams-cli) has real members & unique edges
  assert.ok(hero.engramsHeroGraph, 'Expected engramsHeroGraph 2D subgraph payload');
  assert.equal(hero.engramsHeroGraph.schemas[0].slug, 'graph-ontology-and-rebuild');
  assert.equal(hero.engramsHeroGraph.schemas[0].hop1Count, 12);
  assert.ok(hero.engramsHeroGraph.nodes.length >= 22);
  const engNodeIds = new Set(hero.engramsHeroGraph.nodes.map((n) => n.id));
  const engEdgeTriples = new Set();
  const engAdj = new Map(hero.engramsHeroGraph.nodes.map((n) => [n.id, new Set()]));
  for (const e of hero.engramsHeroGraph.edges) {
    assert.ok(engNodeIds.has(e.source), `Missing engramsHeroGraph edge source ${e.source}`);
    assert.ok(engNodeIds.has(e.target), `Missing engramsHeroGraph edge target ${e.target}`);
    const triple = `${e.source}|${e.target}|${e.rel}`;
    assert.ok(!engEdgeTriples.has(triple), `Duplicate edge in engramsHeroGraph: ${triple}`);
    engEdgeTriples.add(triple);
    engAdj.get(e.source).add(e.target);
    engAdj.get(e.target).add(e.source);
  }
  const engHop1 = [...(engAdj.get('schema:3') || [])];
  assert.equal(engHop1.length, 12, 'Expected all 12 real decision members of engrams-cli schema:3');
  const engReachable = new Set(['schema:3']);
  for (const m of engHop1) {
    assert.match(m, /^decision:\d+$/, `Expected real decision member on schema:3, got ${m}`);
    engReachable.add(m);
    for (const nb of engAdj.get(m) || []) engReachable.add(nb);
  }
  for (const n of hero.engramsHeroGraph.nodes) {
    assert.ok(engReachable.has(n.id), `Node ${n.id} is not reachable in <= 2 hops in engramsHeroGraph`);
  }

  // 4. Verify Superclusters partition the exact 887-node giant component AND all 1,503 nodes cleanly
  const sc = JSON.parse(fs.readFileSync(path.join(outDir, 'superclusters.json'), 'utf-8'));
  assert.equal(sc.territories.length, 7);
  const sumGiant = sc.territories.reduce((acc, t) => acc + t.giantComponentNodes, 0);
  const sumAll = sc.territories.reduce((acc, t) => acc + t.totalNodes, 0);
  assert.equal(sumGiant, 887);
  assert.equal(sumAll, 1503);
  const prNodes = hero.nodes.filter((n) => n.kind === 'pr');
  assert.equal(prNodes.length, 66);
  for (const pn of prNodes) {
    assert.match(pn.id, /^pr:\d+$/);
  }
  const subIds = new Set(sc.subgraphNodes.map((n) => n.id));
  for (const edge of sc.subgraphEdges) {
    assert.ok(subIds.has(edge.source), `Missing subgraph edge source ${edge.source}`);
    assert.ok(subIds.has(edge.target), `Missing subgraph edge target ${edge.target}`);
  }
  const plumesData = JSON.parse(fs.readFileSync(path.join(outDir, 'schema-plumes.json'), 'utf-8'));
  for (const pl of plumesData.plumes) {
    const dotIds = new Set(pl.dots.map((d) => d.id));
    assert.ok(Array.isArray(pl.edges) && pl.edges.length >= 4);
    for (const ed of pl.edges) {
      assert.ok(dotIds.has(ed.source), `Missing constellation edge source ${ed.source} in ${pl.id}`);
      assert.ok(dotIds.has(ed.target), `Missing constellation edge target ${ed.target} in ${pl.id}`);
    }
  }

  // 5. If Astro dist/ has been built, verify compiled index.html & atlas/index.html have zero leaks
  const distDir = path.resolve(__dirname, '..', 'dist');
  for (const relHtml of ['index.html', path.join('atlas', 'index.html')]) {
    const htmlPath = path.join(distDir, relHtml);
    if (fs.existsSync(htmlPath)) {
      const htmlRaw = fs
        .readFileSync(htmlPath, 'utf-8')
        .replace(/stevebrownlee\/(?:engrams-cli(?:\.git)?|engrams\/engrams|engrams|tap\/engrams)/g, 'public-repo');
      assert.deepEqual(
        findForbiddenLeaks(htmlRaw),
        [],
        `Unexpected project-name leak in compiled ${relHtml}`,
      );
    }
  }
});
