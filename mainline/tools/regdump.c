// SPDX-License-Identifier: GPL-2.0-only
/*
 * Dump 32-bit registers through /dev/mem, in the same format as the stock
 * side's "pm r".
 * usage: regdump <ranges file>   (lines: "<addr> <bytes> <name>")
 */

#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <unistd.h>

int main(int argc, char **argv)
{
	FILE *f = argc > 1 ? fopen(argv[1], "r") : NULL;
	int fd = open("/dev/mem", O_RDONLY | O_SYNC);
	long long saddr, slen;
	char name[64];

	if (!f || fd < 0) {
		fprintf(stderr, "usage: regdump <ranges>\n");
		if (f)
			fclose(f);
		if (fd >= 0)
			close(fd);
		return 1;
	}
	while (fscanf(f, "%lli %lli %63s", &saddr, &slen, name) == 3) {
		unsigned long long addr, len, page, i;
		size_t maplen;
		volatile uint32_t *m;

		if (saddr < 0 || slen <= 0 || (saddr & 3)) {
			fprintf(stderr, "%s: invalid range %#llx %#llx\n", name,
				(unsigned long long)saddr, (unsigned long long)slen);
			continue;
		}
		addr = (unsigned long long)saddr;
		len = (unsigned long long)slen;
		page = addr & ~0xfffULL;
		maplen = (addr - page + len + 0xfff) & ~0xfffULL;
		m = mmap(NULL, maplen, PROT_READ, MAP_SHARED, fd, (off_t)page);

		printf("== %s %#llx %#llx\n", name, addr, len);
		if (m == MAP_FAILED) {
			perror("mmap");
			continue;
		}
		for (i = 0; i < len / 4; i++) {
			if (i % 4 == 0)
				printf("%s0x%08llx:", i ? "\n" : "", addr + i * 4);
			printf(" %08x", m[(addr - page) / 4 + i]);
		}
		printf("\n");
		munmap((void *)m, maplen);
	}
	fclose(f);
	close(fd);
	return 0;
}
