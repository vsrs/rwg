(() => {
    const find = id => document.querySelector("#" + id);
    const filter = find("filter");
    const list = find("projects");
    const rows = document.querySelectorAll("#projects button");
    const yards = document.querySelectorAll("#yards button");
    const pad = (n, width) => String(n).padStart(width, "0");
    const project = n => "project-" + pad(n, 3);
    const yard = n => "yard-" + pad(n, 2);
    let scope = 0, selected = 1, revision = 0;

    function select(n) {
        rows[selected - 1].setAttribute("aria-pressed", "false");
        selected = n;
        rows[n - 1].setAttribute("aria-pressed", "true");
        find("name").textContent = project(n);
        find("yard").textContent = yard(Math.ceil(n / 10));
    }
    function apply() {
        const query = filter.value;
        rows.forEach((row, i) => {
            const show = (!scope || scope === Math.floor(i / 10) + 1)
                && project(i + 1).includes(query);
            if (show) row.removeAttribute("hidden");
            else row.setAttribute("hidden", "");
        });
        list.scrollTop = 0;
    }
    yards.forEach((button, i) => button.on("click", () => {
        yards[scope].setAttribute("aria-pressed", "false");
        scope = i;
        button.setAttribute("aria-pressed", "true");
        find("scope").textContent = i ? yard(i) : "All projects";
        if (i) select(10 * i - 9);
        apply();
    }));
    rows.forEach((row, i) => row.on("click", () => select(i + 1)));
    filter.on("input", apply);
    find("refresh").on("click", () => { find("count").textContent = String(++revision); });
    window.on("keydown", e => {
        if ((e.ctrlKey || e.metaKey) && !e.altKey &&
            (e.key.toLowerCase() === "f" || e.code === "KeyF")) {
            e.preventDefault();
            filter.focus();
            filter.select();
        }
    });
})();
