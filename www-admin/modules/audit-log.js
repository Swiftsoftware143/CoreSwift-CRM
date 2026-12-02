/* CoreSwift ADMIN console module: audit-log
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */
TAB_RENDERERS['audit-log'] = () => pageHeader('Audit Log', 'Every change recorded for this workspace, newest first',
      '<button class="btn btn-secondary btn-sm" data-ops="audit-export" onclick="auditExportCsv()">Export CSV</button>') +
    '<div id="auditContent"><div style="text-align:center;padding:40px;color:var(--text-muted)">Loading the audit trail...</div></div>';
TAB_LOADERS['audit-log'] = async () => { await loadAuditTab(); };
