// Own
// Texts, memory, numbers with a point, files and the environment, with a whole C library.
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static int by_number(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }

int main(int argc, char **argv)
{
	printf("arguments %d %s\n", argc, argc > 1 ? argv[1] : "-");
	int v[1000];
	unsigned x = 1;
	for (int i = 0; i < 1000; i++)
		v[i] = (x = x * 1103515245u + 12345u) >> 8 & 0xffff;
	qsort(v, 1000, sizeof *v, by_number);
	unsigned long h = 0;
	for (int i = 0; i < 1000; i++)
		h = h * 31 + v[i];
	printf("sorted %d %d %lx\n", v[0], v[999], h);
	for (double d = 0.1; d < 1e6; d *= 7.3)
		printf("%.17g %.6f %.3e %g\n", d, sqrt(d), sin(d), pow(d, 0.3));
	printf("%Lg %f %f\n", (long double)1 / 3, strtod("3.25e2", 0), (float)1 / 3);
	char *t = malloc(1 << 20);
	memset(t, 'a', 1 << 20);
	t[(1 << 20) - 1] = 0;
	printf("%zu %p\n", strlen(t), (void *)strchr(t, 'b'));
	strcpy(t + 100, "the end");
	printf("%s %d\n", strstr(t, "end"), memcmp(t, t + 1, 98));
	free(t);
	FILE *f = tmpfile();
	fprintf(f, "%d\n", 42);
	rewind(f);
	int n = 0;
	if (fscanf(f, "%d", &n) != 1)
		return 2;
	printf("read %d\n", n);
	return n == 42 ? 7 : 1;
}
