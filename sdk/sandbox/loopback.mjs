import {Server} from 'node:net';
const listen = Server.prototype.listen;
Server.prototype.listen = function (port, ...args) {
  const options = typeof port === 'object' ? port : {port};
  if (Number(options.port) !== Number(process.env.PORT) || options.path)
    throw Error('Use the assigned PORT in the offline sandbox.');
  return listen.call(this, {...options, host:'127.0.0.1'}, ...args.filter(arg => typeof arg === 'function'));
};
