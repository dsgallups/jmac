/* OS / Wine identification shared by all test programs. */
#ifndef WTM_SYSINFO_H
#define WTM_SYSINFO_H

/* Prints os_version=, os_product=, wine_version=, wine_build=, wine_host=. */
void sysinfo_print(void);

/* Returns the Wine version string, or NULL when not running under Wine. */
const char *sysinfo_wine_version(void);

#endif
