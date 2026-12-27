// SPDX-License-Identifier: GPL-2.0-only
/*
 * Publish the modem's diag servers on QRTR and discard what arrives.
 * Stock's diag driver (diagfwd_socket.c) is the server for service 0x1001,
 * instances 0 (CNTL), 2 (DATA) and 4 (DCI); without them the modem's diag
 * task starves once WLAN traffic starts, and the modem crashes.
 * usage: diagsink [-v]
 */

#include <errno.h>
#include <linux/qrtr.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#define DIAG_SVC 0x1001

static const unsigned int instances[] = { 0, 2, 4 };
#define N (sizeof(instances) / sizeof(instances[0]))

static int publish(unsigned int instance)
{
	struct sockaddr_qrtr sq;
	struct qrtr_ctrl_pkt pkt = { 0 };
	socklen_t sl = sizeof(sq);
	int fd = socket(AF_QIPCRTR, SOCK_DGRAM, 0);

	if (fd < 0) {
		perror("qrtr socket");
		return -1;
	}
	if (getsockname(fd, (void *)&sq, &sl)) {
		perror("qrtr getsockname");
		close(fd);
		return -1;
	}
	pkt.cmd = QRTR_TYPE_NEW_SERVER;
	pkt.server.service = DIAG_SVC;
	pkt.server.instance = instance;
	pkt.server.node = sq.sq_node;
	pkt.server.port = sq.sq_port;
	sq.sq_port = QRTR_PORT_CTRL;
	if (sendto(fd, &pkt, sizeof(pkt), 0, (void *)&sq, sizeof(sq)) < 0) {
		perror("publish");
		close(fd);
		return -1;
	}
	return fd;
}

int main(int argc, char **argv)
{
	int verbose = argc > 1 && !strcmp(argv[1], "-v");
	unsigned long bytes[N] = { 0 };
	struct pollfd pfd[N];
	char buf[65536];
	unsigned int i;

	for (i = 0; i < N; i++) {
		pfd[i].fd = publish(instances[i]);
		pfd[i].events = POLLIN;
		if (pfd[i].fd < 0)
			return 1;
	}
	for (;;) {
		if (poll(pfd, N, -1) < 0) {
			if (errno == EINTR)
				continue;
			perror("poll");
			return 1;
		}
		for (i = 0; i < N; i++) {
			struct sockaddr_qrtr from;
			socklen_t sl = sizeof(from);
			ssize_t r;

			if (pfd[i].revents & (POLLERR | POLLHUP | POLLNVAL)) {
				close(pfd[i].fd);
				pfd[i].fd = publish(instances[i]);
				if (pfd[i].fd < 0)
					return 1;
				continue;
			}
			if (!(pfd[i].revents & POLLIN))
				continue;
			r = recvfrom(pfd[i].fd, buf, sizeof(buf), 0, (void *)&from, &sl);
			if (r < 0) {
				if (errno == ENETRESET) {
					close(pfd[i].fd);
					pfd[i].fd = publish(instances[i]);
					if (pfd[i].fd < 0)
						return 1;
				}
				continue;
			}
			if (r == 0)
				continue;
			if (verbose || !bytes[i])
				printf("instance %u: %zd bytes from %u:%u\n", instances[i], r,
				       from.sq_node, from.sq_port);
			fflush(stdout);
			bytes[i] += (unsigned long)r;
		}
	}
}
