// FreeMail Website - Minimal interactivity

const GITHUB_REPO = "lovezm/FreeMail";
const CACHE_KEY = "freemail_github_stars";
const CACHE_DURATION = 60 * 60 * 1000; // 1 hour in milliseconds

interface StarCache {
  stars: number;
  timestamp: number;
}

async function fetchGitHubStars(): Promise<number | null> {
  // Check localStorage cache first
  try {
    const cached = localStorage.getItem(CACHE_KEY);
    if (cached) {
      const data: StarCache = JSON.parse(cached);
      if (Date.now() - data.timestamp < CACHE_DURATION) {
        return data.stars;
      }
    }
  } catch {
    // Ignore cache read errors
  }

  // Fetch from GitHub API
  try {
    const response = await fetch(`https://api.github.com/repos/${GITHUB_REPO}`, {
      headers: { Accept: "application/vnd.github.v3+json" },
    });
    
    if (!response.ok) {
      return null;
    }
    
    const data = await response.json();
    const stars = data.stargazers_count;
    
    if (typeof stars === "number") {
      // Cache the result
      try {
        localStorage.setItem(CACHE_KEY, JSON.stringify({
          stars,
          timestamp: Date.now(),
        }));
      } catch {
        // Ignore cache write errors
      }
      return stars;
    }
  } catch {
    // Network error or JSON parse error
  }
  
  return null;
}

function formatStarCount(stars: number): string {
  if (stars >= 1000) {
    return `${(stars / 1000).toFixed(1)}k`;
  }
  return stars.toString();
}

function updateStarBadges(stars: number): void {
  const starBadges = document.querySelectorAll(".github-stars");
  starBadges.forEach((badge) => {
    badge.textContent = `★ ${formatStarCount(stars)}`;
    (badge as HTMLElement).style.display = "inline";
  });
}

document.addEventListener("DOMContentLoaded", () => {
  // Mobile menu toggle
  const menuBtn = document.querySelector(".mobile-menu-btn");
  const mobileMenu = document.getElementById("mobileMenu");

  menuBtn?.addEventListener("click", () => {
    mobileMenu?.classList.toggle("active");
  });

  // Close mobile menu when clicking a link
  mobileMenu?.querySelectorAll("a").forEach((link) => {
    link.addEventListener("click", () => {
      mobileMenu.classList.remove("active");
    });
  });

  // Smooth scroll for anchor links
  document.querySelectorAll('a[href^="#"]').forEach((anchor) => {
    anchor.addEventListener("click", (e) => {
      const href = (anchor as HTMLAnchorElement).getAttribute("href");
      if (href && href !== "#") {
        const target = document.querySelector(href);
        if (target) {
          e.preventDefault();
          const headerOffset = 80;
          const elementPosition = target.getBoundingClientRect().top;
          const offsetPosition = elementPosition + window.scrollY - headerOffset;
          
          window.scrollTo({
            top: offsetPosition,
            behavior: "smooth",
          });
        }
      }
    });
  });

  // Header background on scroll
  const header = document.querySelector(".header");

  window.addEventListener("scroll", () => {
    const currentScroll = window.scrollY;
    
    if (currentScroll > 50) {
      header?.classList.add("scrolled");
    } else {
      header?.classList.remove("scrolled");
    }
  });

  // Fetch and display GitHub stars
  fetchGitHubStars().then((stars) => {
    if (stars !== null) {
      updateStarBadges(stars);
    }
  });
});
