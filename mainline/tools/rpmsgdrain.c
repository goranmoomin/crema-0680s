// SPDX-License-Identifier: GPL-2.0-only
/*
 * Open GLINK channels on a remoteproc edge and discard what arrives. The
 * modem's diag task starves (and the modem crashes) when nothing on the
 * host opens its DIAG channels, as stock's diag driver does.
 * usage: rpmsgdrain /dev/rpmsg_ctrlN <channel>...
 */

#include <fcntl.h>
#include <linux/rpmsg.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <unistd.h>

#define MAX_CH 8

int main(int argc, char **argv)
{
	struct pollfd pfd[MAX_CH];
	unsigned long bytes[MAX_CH] = { 0 };
	int ctrl, n = 0, i;
	char buf[65536];

	if (argc < 3 || argc - 2 > MAX_CH) {
		fprintf(stderr, "usage: rpmsgdrain /dev/rpmsg_ctrlN <channel>...\n");
		return 1;
	}
	ctrl = open(argv[1], O_RDWR);
	if (ctrl < 0) {
		perror(argv[1]);
		return 1;
	}
	for (i = 2; i < argc; i++) {
		struct rpmsg_endpoint_info ept = { .src = 0xffffffff, .dst = 0xffffffff };
		char path[32];
		int k, fd = -1;

		strncpy(ept.name, argv[i], sizeof(ept.name) - 1);
		if (ioctl(ctrl, RPMSG_CREATE_EPT_IOCTL, &ept)) {
			perror(argv[i]);
			continue;
		}
		/* The new endpoint is the highest numbered /dev/rpmsgN */
		for (k = 63; k >= 0 && fd < 0; k--) {
			struct stat st;

			snprintf(path, sizeof(path), "/dev/rpmsg%d", k);
			if (stat(path, &st) == 0)
				fd = open(path, O_RDWR);
		}
		if (fd < 0) {
			fprintf(stderr, "%s: no endpoint device\n", argv[i]);
			continue;
		}
		printf("%s: %s\n", argv[i], path);
		pfd[n].fd = fd;
		pfd[n].events = POLLIN;
		n++;
	}
	fflush(stdout);
	for (;;) {
		if (poll(pfd, n, -1) < 0)
			break;
		for (i = 0; i < n; i++) {
			ssize_t r;

			if (!(pfd[i].revents & POLLIN))
				continue;
			r = read(pfd[i].fd, buf, sizeof(buf));
			if (r > 0 && bytes[i] == 0)
				printf("channel %d: first %zd bytes\n", i, r), fflush(stdout);
			if (r > 0)
				bytes[i] += r;
		}
	}
	return 0;
}
