/* OS / Wine identification shared by all test programs. */
#ifndef WTM_SYSINFO_H
#define WTM_SYSINFO_H

/* Prints os_version=, os_product=, wine_version=, wine_build=, wine_host=. */
void sysinfo_print(void);
/* The same lines with every key prefixed (`game_os_version=`): fakegame's --key-prefix. */
void sysinfo_print_prefixed(const char *prefix);

/* Returns the Wine version string, or NULL when not running under Wine. */
const char *sysinfo_wine_version(void);

#endif
