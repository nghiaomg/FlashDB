import { mount } from 'svelte';
import App from './App.svelte';
import './styles/radix.css';
import './styles/global.css';

const target = document.getElementById('app');
if (!target) throw new Error('#app element is missing');

const app = mount(App, { target });

export default app;
