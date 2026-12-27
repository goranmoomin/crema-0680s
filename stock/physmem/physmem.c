// SPDX-License-Identifier: GPL-2.0-only
/*
 * /dev/physmem for the stock Onyx 4.4 kernel, which has no /dev/mem.
 * pread/pwrite at offset X access physical address X with 32-bit MMIO
 * accesses. With bit 40 of the offset set, the address is RAM instead and
 * is accessed through memremap. With bit 41 set, pread reads kernel virtual
 * address X | 0xffffff8000000000 (39-bit VA) through probe_kernel_read.
 */

#include <linux/fs.h>
#include <linux/kallsyms.h>
#include <linux/io.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/slab.h>
#include <linux/uaccess.h>

/* The stock kernel's module loader needs the (empty) PLT section of its module.lds */
asm(".section .plt, \"aw\", %nobits\n.space 1\n.previous");

#define PHYSMEM_RAM	(1ULL << 40)
#define PHYSMEM_KVA	(1ULL << 41)
#define KVA_BASE	0xffffff8000000000ULL
#define PHYSMEM_MAX	(1 << 20)

/*
 * MDSS registers hang the bus while the display is off. Vote for the clocks
 * the way stock's debugfs register dump does: mdss_res->debug_enable_clock,
 * a function pointer at offset 0x788 (from the decompiled
 * mdss_debug_base_reg_read).
 */
#define MDSS_START	0xc900000
#define MDSS_END	0xca00000

static void **mdss_res;

static bool overlaps_mdss(u64 addr, size_t len)
{
	return len > 0 && addr < MDSS_END && len > (MDSS_START > addr ? MDSS_START - addr : 0);
}

static void mdss_clk(u64 addr, size_t len, int on)
{
	void (*fn)(int);

	if (!overlaps_mdss(addr, len))
		return;
	fn = *(void (**)(int))((char *)*mdss_res + 0x788);
	if (fn)
		fn(on);
}

static void *map(u64 addr, size_t len, bool *ram)
{
	*ram = addr & PHYSMEM_RAM;
	if (!*ram && !mdss_res && overlaps_mdss(addr, len))
		return NULL;
	addr &= ~PHYSMEM_RAM;
	if (*ram)
		return memremap(addr, len, MEMREMAP_WB);
	return ioremap(addr, len);
}

static void unmap(void *p, bool ram)
{
	if (ram)
		memunmap(p);
	else
		iounmap((void __iomem *)p);
}

static ssize_t physmem_read(struct file *f, char __user *ubuf, size_t count, loff_t *ppos)
{
	loff_t pos = 0;
	void *kbuf, *p;
	bool ram;
	size_t i;
	ssize_t ret;

	if (*ppos < 0 || count > PHYSMEM_MAX || (count & 3) || (*ppos & 3))
		return -EINVAL;
	kbuf = kmalloc(count, GFP_KERNEL);
	if (!kbuf)
		return -ENOMEM;
	if (*ppos & PHYSMEM_KVA) {
		void *va = (void *)((*ppos & ~PHYSMEM_KVA) | KVA_BASE);

		ret = probe_kernel_read(kbuf, va, count) ? -EFAULT :
		      simple_read_from_buffer(ubuf, count, &pos, kbuf, count);
		if (ret > 0)
			*ppos += ret;
		kfree(kbuf);
		return ret;
	}
	p = map(*ppos, count, &ram);
	if (!p) {
		kfree(kbuf);
		return -ENOMEM;
	}
	if (ram) {
		memcpy(kbuf, p, count);
	} else {
		mdss_clk(*ppos, count, 1);
		for (i = 0; i < count; i += 4)
			((u32 *)kbuf)[i / 4] = readl((void __iomem *)p + i);
		mdss_clk(*ppos, count, 0);
	}
	unmap(p, ram);
	ret = simple_read_from_buffer(ubuf, count, &pos, kbuf, count);
	if (ret > 0)
		*ppos += ret;
	kfree(kbuf);
	return ret;
}

static ssize_t physmem_write(struct file *f, const char __user *ubuf, size_t count, loff_t *ppos)
{
	loff_t pos = 0;
	void *kbuf, *p;
	bool ram;
	size_t i;
	ssize_t ret;

	if (*ppos < 0 || (*ppos & PHYSMEM_KVA) || count > PHYSMEM_MAX || (count & 3) || (*ppos & 3))
		return -EINVAL;
	kbuf = kmalloc(count, GFP_KERNEL);
	if (!kbuf)
		return -ENOMEM;
	ret = simple_write_to_buffer(kbuf, count, &pos, ubuf, count);
	if (ret != count) {
		kfree(kbuf);
		return ret < 0 ? ret : -EFAULT;
	}
	p = map(*ppos, count, &ram);
	if (!p) {
		kfree(kbuf);
		return -ENOMEM;
	}
	if (ram) {
		memcpy(p, kbuf, count);
	} else {
		mdss_clk(*ppos, count, 1);
		for (i = 0; i < count; i += 4)
			writel(((u32 *)kbuf)[i / 4], (void __iomem *)p + i);
		mdss_clk(*ppos, count, 0);
	}
	unmap(p, ram);
	*ppos += count;
	kfree(kbuf);
	return count;
}

static const struct file_operations physmem_fops = {
	.owner = THIS_MODULE,
	.llseek = default_llseek,
	.read = physmem_read,
	.write = physmem_write,
};

static struct miscdevice physmem_dev = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "physmem",
	.fops = &physmem_fops,
};

static int __init physmem_init(void)
{
	void **res = (void **)kallsyms_lookup_name("mdss_res");
	void *want = (void *)kallsyms_lookup_name("mdss_debug_enable_clock");

	/* Only trust the offset if it holds the function we expect */
	if (res && *res && *(void **)((char *)*res + 0x788) == want)
		mdss_res = res;
	pr_info("physmem: mdss clock vote %s\n", mdss_res ? "ok" : "unavailable, MDSS access refused");
	return misc_register(&physmem_dev);
}

static void __exit physmem_exit(void)
{
	misc_deregister(&physmem_dev);
}

module_init(physmem_init);
module_exit(physmem_exit);
MODULE_LICENSE("GPL");
