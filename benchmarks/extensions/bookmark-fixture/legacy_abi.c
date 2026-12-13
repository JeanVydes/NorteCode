/* ABI marker only. The fixture deliberately has no plugin factory. */
#include <stdint.h>

uint32_t norte_plugin_abi_version(void) {
    return STALE_ABI;
}
