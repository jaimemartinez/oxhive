/*
 * While a page has something translated, each write to it goes the long way,
 * which drops only what that write touches. Memory that is filled again with
 * something else pays it for each of its writes. So after a few in a row to
 * the same page, all that it has translated is dropped at once, and the rest
 * of the writes go the short way. A page that is code and data at the same
 * time would be translated again each time: each time it asks for double.
 */
#define WHOLE_PAGE_WRITES 8

static bool drop_whole_page(ram_addr_t page)
{
    static __thread ram_addr_t last = -1;
    static __thread unsigned writes;
    static __thread struct {
        ram_addr_t page;
        unsigned times;
    } dropped[256];
    unsigned i = (page >> TARGET_PAGE_BITS) % ARRAY_SIZE(dropped);
    unsigned times = dropped[i].page == page ? dropped[i].times : 0;

    if (page != last) {
        last = page;
        writes = 0;
    }
    if (++writes < WHOLE_PAGE_WRITES << times) {
        return false;
    }
    writes = 0;
    dropped[i].page = page;
    dropped[i].times = MIN(times + 1, 16);
    return true;
}

