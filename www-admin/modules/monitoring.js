/* CoreSwift ADMIN console module: monitoring
 * Extracted verbatim from the single-file admin console (kanban t_19b1ae8a).
 */
TAB_RENDERERS['monitoring'] = () => monitoringShell();
TAB_LOADERS['monitoring'] = async () => { await loadMonitoringTab(); };
