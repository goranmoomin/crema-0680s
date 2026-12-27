// SPDX-License-Identifier: GPL-2.0-only
/*
 * Open GLINK channels on a remoteproc edge and discard what arrives. The
 * modem's diag task starves (and the modem crashes) when nothing on the
 * host opens its DIAG channels, as stock's diag driver does.
 * usage: rpmsgdrain /dev/rpmsg_ctrlN <channel>...
 */

#include <errno.h>
#include <fcntl.h>
#include <linux/rpmsg.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <unistd.h>

#define MAX_CH 8
#define MAX_DEV 64

static int open_new_ept(const char *name, const unsigned char *seen)
{
	char sys[64], dev[32], ename[64];
	int k, attempt;

	for (attempt = 0; attempt < 20; attempt++) {
		for (k = 0; k < MAX_DEV; k++) {
			FILE *f;
			size_t len;

			if (seen[k])
				continue;
			snprintf(sys, sizeof(sys), "/sys/class/rpmsg/rpmsg%d/name", k);
			f = fopen(sys, "r");
			if (!f)
				continue;
			if (!fgets(ename, sizeof(ename), f)) {
				fclose(f);
				continue;
			}
			fclose(f);
			len = strlen(ename);
			if (len && ename[len - 1] == '\n')
				ename[len - 1] = 0;
			if (strcmp(ename, name))
				continue;
			snprintf(dev, sizeof(dev), "/dev/rpmsg%d", k);
			return open(dev, O_RDWR);
		}
		usleep(25000);
	}
	return -1;
}

int main(int argc, char **argv)
{
	struct pollfd pfd[MAX_CH];
	unsigned long bytes[MAX_CH] = { 0 };
	unsigned char seen[MAX_DEV] = { 0 };
	int ctrl, n = 0, alive, i, k;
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
	for (k = 0; k < MAX_DEV; k++) {
		struct stat st;
		char path[32];

		snprintf(path, sizeof(path), "/dev/rpmsg%d", k);
		if (stat(path, &st) == 0)
			seen[k] = 1;
	}
	for (i = 2; i < argc; i++) {
		struct rpmsg_endpoint_info ept = { .src = 0xffffffff, .dst = 0xffffffff };
		int fd;

		strncpy(ept.name, argv[i], sizeof(ept.name) - 1);
		if (ioctl(ctrl, RPMSG_CREATE_EPT_IOCTL, &ept)) {
			perror(argv[i]);
			continue;
		}
		fd = open_new_ept(argv[i], seen);
		if (fd < 0) {
			fprintf(stderr, "%s: no endpoint device\n", argv[i]);
			continue;
		}
		for (k = 0; k < MAX_DEV; k++) {
			struct stat st;
			char path[32];

			snprintf(path, sizeof(path), "/dev/rpmsg%d", k);
			if (!seen[k] && stat(path, &st) == 0) {
				seen[k] = 1;
				printf("%s: %s\n", argv[i], path);
			}
		}
		pfd[n].fd = fd;
		pfd[n].events = POLLIN;
		n++;
	}
	fflush(stdout);
	if (!n) {
		fprintf(stderr, "rpmsgdrain: no endpoints opened\n");
		return 1;
	}
	alive = n;
	while (alive > 0) {
		if (poll(pfd, (nfds_t)n, -1) < 0) {
			if (errno == EINTR)
				continue;
			perror("poll");
			return 1;
		}
		for (i = 0; i < n; i++) {
			ssize_t r;

			if (pfd[i].fd < 0)
				continue;
			if (pfd[i].revents & (POLLERR | POLLHUP | POLLNVAL)) {
				close(pfd[i].fd);
				pfd[i].fd = -1;
				alive--;
				continue;
			}
			if (!(pfd[i].revents & POLLIN))
				continue;
			r = read(pfd[i].fd, buf, sizeof(buf));
			if (r > 0 && bytes[i] == 0) {
				printf("channel %d: first %zd bytes\n", i, r);
				fflush(stdout);
			}
			if (r > 0)
				bytes[i] += (unsigned long)r;
		}
	}
	return 0;
}
