// SPDX-License-Identifier: GPL-2.0-only
/*
 * Count edges on a TLMM GPIO for a while, with the line requested as input.
 * usage: gpiowatch <line> <ms>
 */

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>

#include <linux/gpio.h>

static long long now_ms(void)
{
	struct timespec ts;

	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec * 1000LL + ts.tv_nsec / 1000000;
}

int main(int argc, char **argv)
{
	struct gpio_v2_line_request req = {
		.num_lines = 1,
		.consumer = "gpiowatch",
		.config.flags = GPIO_V2_LINE_FLAG_INPUT | GPIO_V2_LINE_FLAG_EDGE_RISING |
				GPIO_V2_LINE_FLAG_EDGE_FALLING,
	};
	struct gpio_v2_line_event ev;
	unsigned int rising = 0, falling = 0;
	unsigned long long first = 0, last = 0;
	long long end;
	int chip;

	if (argc != 3) {
		fprintf(stderr, "usage: gpiowatch <line> <ms>\n");
		return 1;
	}
	req.offsets[0] = (unsigned int)strtoul(argv[1], NULL, 10);
	chip = open("/dev/gpiochip0", O_RDWR);
	if (chip < 0 || ioctl(chip, GPIO_V2_GET_LINE_IOCTL, &req)) {
		perror("line request");
		if (chip >= 0)
			close(chip);
		return 1;
	}
	close(chip);
	end = now_ms() + atoi(argv[2]);
	while (now_ms() < end) {
		struct pollfd p = { .fd = req.fd, .events = POLLIN };
		int pr = poll(&p, 1, 50);

		if (pr < 0) {
			if (errno == EINTR)
				continue;
			perror("poll");
			break;
		}
		if (pr == 0)
			continue;
		if (read(req.fd, &ev, sizeof(ev)) != sizeof(ev))
			break;
		if (ev.id == GPIO_V2_LINE_EVENT_RISING_EDGE)
			rising++;
		else
			falling++;
		if (!first)
			first = ev.timestamp_ns;
		last = ev.timestamp_ns;
	}
	close(req.fd);
	printf("gpio %s: %u rising, %u falling over %.1f ms of events\n", argv[1], rising,
	       falling, (double)(last - first) / 1e6);
	return 0;
}
